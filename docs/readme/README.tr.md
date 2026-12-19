<h1 align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/icon.png" alt="" width="64" valign="middle" /> loomfox
</h1>

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-E8772E?style=flat" alt="Lisans: MIT veya Apache-2.0" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-E8772E?style=flat" alt="Rust ve GPUI ile geliştirildi" />
  <img src="https://img.shields.io/badge/macOS-ready-2E2E2E?style=flat" alt="macOS: hazır" />
  <img src="https://img.shields.io/badge/Windows%20%7C%20Linux-in%20progress-555?style=flat" alt="Windows ve Linux: geliştiriliyor" />
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <a href="README.zh-CN.md">中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.pt.md">Português</a> · <a href="README.ru.md">Русский</a></sub>
</p>

<h2 align="center">Yapay zekâ ajanlarını tek bir ekip olarak yönet.</h2>

<p align="center">
  Claude Code, Codex ya da Gemini CLI'ı zaten kullanıyorsun. Beşini aynı anda çalıştırınca her şey dağılıyor: her ajan kendi terminal sekmesinde duruyor ve hangisinin takıldığını kimse bilmiyor. Loomfox onları tek bir ekip olarak çalıştırır. Ajanları bot olarak işe al, tek bir görev paylaş; lider bot onu diğer botlara böler. Her bot kendi git worktree'sinde paralel çalışır ve sana yalnızca kararlar gelir: bir onay, bir soru, bir pull request.
</p>

<p align="center">
  <img src="../../docs/assets/readme/agents/claude.svg" alt="Claude Code" title="Claude Code" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/openai.svg" alt="Codex" title="Codex" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/googlegemini.svg" alt="Gemini CLI" title="Gemini CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/cursor.svg" alt="Cursor Agent" title="Cursor Agent" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/githubcopilot.svg" alt="GitHub Copilot CLI" title="GitHub Copilot CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/opencode.svg" alt="OpenCode" title="OpenCode" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/qwen.svg" alt="Qwen Code" title="Qwen Code" height="26" />
  <br />
  <sub>Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Qwen Code · Goose · Aider · Amp · Grok · Kiro · Devin · Factory Droid · Crush</sub>
</p>

<h3 align="center"><a href="#install"><ins>Kurulum</ins></a> &nbsp;·&nbsp; <a href="https://loomfox.ai"><ins>Web sitesi</ins></a> &nbsp;·&nbsp; <a href="https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md"><ins>Geliştirme</ins></a></h3>

<p align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/home.png" alt="Loomfox'ta bir şirketin ana sayfası: hedef, bütçe uyarısı, birine görev verme kutusu, görev listesi ve seni bekleyenler" width="960" />
</p>

## Neden Loomfox

1. **Her ajanda bot işe al.** 16 tanesi hazır: Claude Code, Codex, Gemini CLI, Cursor Agent, OpenCode, Goose, Amp, Aider ve daha fazlası.
2. **Tek bir görev paylaş.** Lider bot onu böler, sırayı belirler ve her parçayı bir bota verir.
3. **Paralel çalışırlar.** Her biri kendi worktree'sinde ve terminalinde, kendi belleği ve becerileriyle.
4. **Sana yalnızca kararlar gelir.** Onaylar, sorular ve merge'ler Needs you'da toplanır; geri kalan her şey kendi kendine yürür.

Rust ile yazıldığı için hafif: Orca'nın belleğinin yedide biri (101 MB'a karşı 763 MB) ve üç kat daha hızlı açılır (0,57 sn'ye karşı 1,76 sn), [aynı Mac'te ölçüldü](https://github.com/loomfoxAI/loomfox/tree/main/bench).

Herkes en iyi tek ajanı yapmak için yarışıyor. Her biri kendi uygulamasında, kendi faturası ve belleğiyle yaşıyor; hiçbiri ne ekibinle ne de birbiriyle çalışıyor. Birlikte çalışacakları, yapımcılarının onları satabileceği yeri henüz kimse kurmadı.

Loomfox o yer.

- **Her ajanı işe al:** her biri tek bir ekipte bot olur.
- **İstediğin zaman kov, iş kalır:** bellek, beceriler ve dosyalar sana ait düz klasörlerde durur; sonraki bot kaldığı yerden devam eder.
- **Sürü halinde çalıştır:** lider bot bir hedefi birçok bota böler ve sana rapor verir.
- **İnsanlarla yan yana çalış:** iş arkadaşlarını davet et, kanalları ve onayları paylaş. _Loomfox Cloud ile yakında._
- **Ajanını sat:** ajan yapımcıları ajanlarını Market'te listeleyecek, her şirket onları bot olarak işe alabilecek. _Yakında._

## Nedir?

Loomfox, üç modu olan tek bir uygulamadır:

| Mod | Kimin için | Ne yaparsın |
| --- | --- | --- |
| **Companies** (Şirketler) | kurucular ve ekipler | Bir AI şirketi kur: organizasyon şemasında botlar, kanallar, görevler, onaylar ve bütçeler. |
| **Code** (Kod) | geliştiriciler | Ajanlarla kod yaz: projeler, her görev için bir worktree, terminaller, diff'ler ve merge'ler. |
| **Market** (Pazar) | _yakında_ | Şirketindeki botların yaptığı işi sat. |

Her bot, zaten kullandığın bir ajan üzerinde çalışır; bir adı, rolü, ruhu, becerileri ve aylık bütçesi vardır.
Loomfox oturumlarını başlatır, işi aralarında paylaştırır ve sana yalnızca seni bekleyen şeyleri gösterir.

## Özellikler

<table>
<tr>
<td width="50%" valign="middle">

### Kanallar ve bir lider

Slack'te yazar gibi bir kanala mesaj at. İşi birine vermek için botu @ ile an. Kimseyi anmazsan
işi lider botun dağıtır. Yanıtlar, okunmamış sayıları ve her botla birebir sohbet hazır gelir.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/channel.png" alt="Kimseye yazılmamış bir mesajın altında 'Reed will hand this out' görünen #launch kanalı" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Her görev için bir worktree

Her görevin kendi branch'i ve klasörü olur. Terminalleri, dosyaları, tarayıcıyı ya da telefon simülatörünü sekmelerde aç,
değişiklikleri incele, sonra merge et ya da at. Uygulamadan çıksan veya güncellesen de ajan oturumları çalışmaya devam eder.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/code.png" alt="Code modu: solda botlar ve projeler, ortada bir görevin terminali, sağda dosyalar" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Ruhu olan botlar

Bot, bir ajan artı onun kim olduğudur: rolü, yöneticisi, talimatları, `SOUL.md` dosyası, becerileri, bağlayıcıları ve
bütçesi. İstediğin botu tarif et, Loomfox senin için bir taslak hazırlasın. Botlar varsayılan olarak temiz başlar,
kişisel eklentilerin ve hook'ların olmadan, ama izin kurallarını korurlar.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/worker.png" alt="Rolü, görevleri, ruhu, becerileri ve bağlayıcılarıyla bir botun sayfası" width="100%" /></td>
</tr>
</table>

- **Botlar işi birbirine devreder.** Lider bir görev oluşturur, bir botu göreve başlatır ve sırasını bitirir.
  Bot işi `loomfox done` ile tamamlar, rapor da lideri uyandırır. Polling yok.
- **Needs you.** Onaylar, sorular, tıkanmış görevler ve bir prompt'ta bekleyen ajanlar tek bir listede toplanır.
  Loomfox, bir ajanın izin ya da güven sorusunu asla senin yerine yanıtlamaz.
- **İş akışları.** Tekrarlanabilir bir iş akışı taslağı için liderinle sohbet et, deneme çalıştırması yap, sonra bir zamanlamayla çalıştır.
- **Bütçeler.** Her botun aylık bir limiti vardır. Loomfox %90'da uyarır, %100'de durdurur.
- **`loomfox` komutu.** Uygulamanın yaptığı her şeyi insanlar da ajanlar da kabuktan yapabilir. Uygulamayla gelen iki
  beceri, ajanlara bu komutu kullanmayı öğretir.

## Desteklenen ajanlar

Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Amp · Aider ·
Factory Droid · Grok · Qwen Code · Goose · Crush · Kiro CLI · Devin CLI · Claude Agent Teams

Başka herhangi bir komut satırı ajanını Settings › Agents bölümünden ekleyebilirsin. Loomfox, kurulu olan ve
oturum açtığın ajanları kendi oturumlarıyla çalıştırır.

## 8 GB'lık bir dizüstü için bile yeterince hafif

Loomfox bir tarayıcı çalıştırmak yerine kendi arayüzünü GPU üzerinde çizer.

| | Loomfox 0.1.0 | Orca 1.4.286 |
| --- | --- | --- |
| Açılıştan sonra bellek | **101 MB** | 763 MB |
| İlk pencereye kadar geçen süre | **0,57 sn** | 1,76 sn |
| Başlatma için CPU | **0,62 sn** | 8,36 sn |
| Boştayken CPU | **%0,55** | %2,90 |

<sub>4 Aralık 2026'da bir MacBook Pro'da (M3 Max, macOS 26.2) ölçülmüştür. Bir ısınma turunun ardından 5 açılışın medyanıdır; her uygulama
temiz bir profille açılmıştır. Bellek, açılıştan 60 saniye sonra uygulamanın tüm süreçlerinin fiziksel bellek kullanımıdır.
Kabuklar ve kodlama ajanları iki uygulamada da aynı maliyete sahip olduğu için sayılmamıştır. Senin sonuçların farklı olabilir.</sub>

<a id="install"></a>
## Kurulum

Loomfox bugün macOS'ta çalışıyor. Windows ve Linux sürümleri üzerinde çalışılıyor.

**Kaynaktan derle** (Rust gerekir; toolchain sürümü `rust-toolchain.toml` içinde sabitlenmiştir):

```sh
git clone https://github.com/loomfoxAI/loomfox.git loomfox
cd loomfox
scripts/bundle-macos.sh --install   # Loomfox.app'i /Applications içine derler ve loomfox komutunu bağlar
```

İmzalı indirmeler ve `cargo install loomfox` ilk sürümle birlikte geliyor.

Loomfox'u aç; ilk kurulum, şirket kurmak için mi yoksa kod yazmak için mi geldiğini sorar, ajanlarını bulur
ve `loomfox` komutuyla becerilerini kurmayı önerir. Verilerin `~/loomfox` içinde düz dosyalar (TOML ve Markdown)
olarak durur; yani okuyabilir, yedekleyebilir ya da git'e koyabilirsin.

## `loomfox` komutu

```sh
loomfox status                                        # klasör, şirket, oturum sunucusu
loomfox task create --project web --title "Fix the signup form" --worker ren --start --agent claude
loomfox agent read <session> --follow                 # ajanın ekranında ne görünüyor
loomfox approval list                                 # seni bekleyenler
loomfox agent-context                                 # ajanlar için tüm komutlar, JSON olarak
```

Her komuta `--json` ekleyebilirsin. Tam başvuru belgesi [docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md#the-loomfox-command) içinde.

## Geliştirme

```sh
cargo run -p loomfox-app                     # uygulama
cargo run -p loomfox -- status               # komut
cargo test --workspace
cargo clippy --workspace --all-targets
```

Workspace, bir GPUI uygulaması (`app/`) ve beş crate'ten oluşur: `loomfox-core` (şirketler, botlar, görevler, diskte),
`loomfox-agents` (ajan kataloğu ve oturum kayıtları), `loomfox-term` (terminaller), `loomfox-host` (ajanları çalışır
durumda tutan oturum sunucusu) ve `loomfox-cli`. Mimari, derleme notları ve test araçları
[docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md) içinde.

## Katkıda bulunma

Issue'lar ve pull request'ler memnuniyetle karşılanır. Önce [CONTRIBUTING.md](https://github.com/loomfoxAI/loomfox/blob/main/CONTRIBUTING.md) dosyasını oku; basit bir düzeltmeden
büyük işler için, kapsamda anlaşabilmemiz adına önce bir issue aç. Güvenlik sorunlarını
[SECURITY.md](https://github.com/loomfoxAI/loomfox/blob/main/SECURITY.md) dosyasında anlatıldığı gibi gizli olarak bildir.

## Lisans

Tercihine göre [Apache License 2.0](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-APACHE) veya [MIT](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-MIT) lisansı altında lisanslanmıştır.
Üçüncü taraf kodların atıfları [THIRD_PARTY_NOTICES.md](https://github.com/loomfoxAI/loomfox/blob/main/THIRD_PARTY_NOTICES.md) içindedir.

Copyright (c) 2026 Digital Native, CO. Loomfox adı, logosu ve tilki çizimleri Digital Native, CO'nun ticari markalarıdır
ve kod lisansının kapsamında değildir; bkz. [TRADEMARKS.md](https://github.com/loomfoxAI/loomfox/blob/main/TRADEMARKS.md).

Ajan adları ve logoları sahiplerine aittir; Loomfox onlarla bağlantılı değildir ve onlar tarafından desteklenmemektedir. Logolar [Simple Icons](https://simpleicons.org) (CC0) kaynaklıdır.
