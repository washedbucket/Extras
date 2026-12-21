# Libs

[English](#libs) · [Türkçe](#türkçe) · [Español](#español) · [Русский](#русский) · [中文](#中文) · [日本語](#日本語)

The crates the Cascade repositories share: my own versions of general-purpose libraries, written from scratch with no outside crates, plus the `extras` foundation (data folder, vault, hashing, compression, passwords, JSON-RPC and more, with no AI in it). The repository folder is named `Libs`, which is the name the other repositories' path dependencies use, so clone Libs into a folder called `Libs`.

| Area | Crates |
| --- | --- |
| Foundation | `extras` and its split-out parts (`extras-aes`, `extras-chacha`, `extras-sha2`, `extras-p256`, `extras-x25519`, `extras-ed25519`, `extras-rsa`, `extras-vault`, `extras-store`, `extras-zip`, `extras-flate`, `extras-lz`, `extras-fs` and more), `curvek1`, `saltvault`, `spongehash`, `runeset`, `scratchdir` |
| Language runtime | `anyfault` (anyhow), `errderive` (thiserror), `marshl` and `marshl-json` (serde), `awsync` (tokio), `crewpar` and `solopar` (rayon), `argwise` (clap), `logline` (log), `timekeep` (chrono), `ratiolite`, `alignwrap`, `numderive-lite`, `argenum-derive`, `blankderive`, `coldpath`, `profstub` |
| Text and data | `tomlet` (TOML), `yamlet` (YAML), `markpull` (Markdown), `rexa` (regular expressions), `waylink` (URLs), `pagepdf` (PDF), `packzip` (ZIP), `rasterkit` (PNG, JPEG, GIF, WebP and BMP images) |
| Code analysis | `parsegrove` (syntax trees) with grammars for C, C++, Go, Java, JavaScript, Python, Rust and TypeScript, `watasm` (WebAssembly text) |
| System | `sysprobe`, `fswatchr`, `mapview`, `dylink`, `ptyport`, `termwire`, `termcanvas`, `winraw`, `cbind`, `gpucompute`, `cmdcheck`, `extras-arduino` |

`typefoundry/` builds the font used by the Cascade apps. The audio and video codecs live in Mediaplumber.

Each crate has a `README.md`. The source is the documentation: every file starts with a comment that says what it does.

License: BSD 3-Clause, see [LICENSE.md](LICENSE.md).

---

## Türkçe

### Libs

Cascade depolarının ortak kullandığı crate'ler: genel amaçlı kütüphanelerin, dış crate kullanılmadan sıfırdan yazılmış kendi sürümlerimiz ve `extras` temeli (veri klasörü, kasa, karma, sıkıştırma, parolalar, JSON-RPC ve daha fazlası; içinde yapay zekâ yoktur). Depo klasörünün adı `Libs`tir; diğer depoların yol bağımlılıkları bu adı kullanır, bu yüzden Libs'i `Libs` adlı bir klasöre klonlayın.

| Alan | Crate'ler |
| --- | --- |
| Temel | `extras` ve ayrılmış parçaları (`extras-aes`, `extras-chacha`, `extras-sha2`, `extras-p256`, `extras-x25519`, `extras-ed25519`, `extras-rsa`, `extras-vault`, `extras-store`, `extras-zip`, `extras-flate`, `extras-lz`, `extras-fs` ve daha fazlası), `curvek1`, `saltvault`, `spongehash`, `runeset`, `scratchdir` |
| Dil çalışma zamanı | `anyfault` (anyhow), `errderive` (thiserror), `marshl` ve `marshl-json` (serde), `awsync` (tokio), `crewpar` ve `solopar` (rayon), `argwise` (clap), `logline` (log), `timekeep` (chrono), `ratiolite`, `alignwrap`, `numderive-lite`, `argenum-derive`, `blankderive`, `coldpath`, `profstub` |
| Metin ve veri | `tomlet` (TOML), `yamlet` (YAML), `markpull` (Markdown), `rexa` (düzenli ifadeler), `waylink` (URL'ler), `pagepdf` (PDF), `packzip` (ZIP), `rasterkit` (PNG, JPEG, GIF, WebP ve BMP görüntüleri) |
| Kod analizi | `parsegrove` (sözdizimi ağaçları); C, C++, Go, Java, JavaScript, Python, Rust ve TypeScript dilbilgileriyle, `watasm` (WebAssembly metni) |
| Sistem | `sysprobe`, `fswatchr`, `mapview`, `dylink`, `ptyport`, `termwire`, `termcanvas`, `winraw`, `cbind`, `gpucompute`, `cmdcheck`, `extras-arduino` |

`typefoundry/`, Cascade uygulamalarının kullandığı yazı tipini derler. Ses ve video kodekleri Mediaplumber içinde bulunur.

Her crate'in bir `README.md` dosyası vardır. Kaynak kod belgelendirmedir: her dosya ne yaptığını anlatan bir yorumla başlar.

Lisans: BSD 3-Clause, bkz. [LICENSE.md](LICENSE.md).

---

## Español

### Libs

Los crates que comparten los repositorios de Cascade: nuestras propias versiones de bibliotecas de uso general, escritas desde cero sin crates externos, y la base `extras` (carpeta de datos, almacén cifrado, hashes, compresión, contraseñas, JSON-RPC y más, sin IA). La carpeta del repositorio se llama `Libs`, que es el nombre que usan las dependencias por ruta de los demás repositorios, así que clona Libs en una carpeta llamada `Libs`.

| Área | Crates |
| --- | --- |
| Base | `extras` y sus partes separadas (`extras-aes`, `extras-chacha`, `extras-sha2`, `extras-p256`, `extras-x25519`, `extras-ed25519`, `extras-rsa`, `extras-vault`, `extras-store`, `extras-zip`, `extras-flate`, `extras-lz`, `extras-fs` y más), `curvek1`, `saltvault`, `spongehash`, `runeset`, `scratchdir` |
| Entorno de ejecución del lenguaje | `anyfault` (anyhow), `errderive` (thiserror), `marshl` y `marshl-json` (serde), `awsync` (tokio), `crewpar` y `solopar` (rayon), `argwise` (clap), `logline` (log), `timekeep` (chrono), `ratiolite`, `alignwrap`, `numderive-lite`, `argenum-derive`, `blankderive`, `coldpath`, `profstub` |
| Texto y datos | `tomlet` (TOML), `yamlet` (YAML), `markpull` (Markdown), `rexa` (expresiones regulares), `waylink` (URL), `pagepdf` (PDF), `packzip` (ZIP), `rasterkit` (imágenes PNG, JPEG, GIF, WebP y BMP) |
| Análisis de código | `parsegrove` (árboles de sintaxis) con gramáticas para C, C++, Go, Java, JavaScript, Python, Rust y TypeScript, `watasm` (texto de WebAssembly) |
| Sistema | `sysprobe`, `fswatchr`, `mapview`, `dylink`, `ptyport`, `termwire`, `termcanvas`, `winraw`, `cbind`, `gpucompute`, `cmdcheck`, `extras-arduino` |

`typefoundry/` compila la fuente que usan las aplicaciones de Cascade. Los códecs de audio y vídeo están en Mediaplumber.

Cada crate tiene un `README.md`. El código fuente es la documentación: cada archivo empieza con un comentario que explica lo que hace.

Licencia: BSD 3-Clause, véase [LICENSE.md](LICENSE.md).

---

## Русский

### Libs

Крейты, которые используют репозитории Cascade: наши собственные версии распространённых библиотек общего назначения, написанные с нуля без внешних крейтов, а также основа `extras` (папка данных, хранилище, хеширование, сжатие, пароли, JSON-RPC и другое, без ИИ). Папка репозитория называется `Libs` — так её имя указано в путевых зависимостях других репозиториев, поэтому клонируйте Libs в папку с именем `Libs`.

| Область | Крейты |
| --- | --- |
| Основа | `extras` и вынесенные из него части (`extras-aes`, `extras-chacha`, `extras-sha2`, `extras-p256`, `extras-x25519`, `extras-ed25519`, `extras-rsa`, `extras-vault`, `extras-store`, `extras-zip`, `extras-flate`, `extras-lz`, `extras-fs` и другие), `curvek1`, `saltvault`, `spongehash`, `runeset`, `scratchdir` |
| Среда выполнения языка | `anyfault` (anyhow), `errderive` (thiserror), `marshl` и `marshl-json` (serde), `awsync` (tokio), `crewpar` и `solopar` (rayon), `argwise` (clap), `logline` (log), `timekeep` (chrono), `ratiolite`, `alignwrap`, `numderive-lite`, `argenum-derive`, `blankderive`, `coldpath`, `profstub` |
| Текст и данные | `tomlet` (TOML), `yamlet` (YAML), `markpull` (Markdown), `rexa` (регулярные выражения), `waylink` (URL), `pagepdf` (PDF), `packzip` (ZIP), `rasterkit` (изображения PNG, JPEG, GIF, WebP и BMP) |
| Анализ кода | `parsegrove` (синтаксические деревья) с грамматиками для C, C++, Go, Java, JavaScript, Python, Rust и TypeScript, `watasm` (текст WebAssembly) |
| Система | `sysprobe`, `fswatchr`, `mapview`, `dylink`, `ptyport`, `termwire`, `termcanvas`, `winraw`, `cbind`, `gpucompute`, `cmdcheck`, `extras-arduino` |

`typefoundry/` собирает шрифт, который используют приложения Cascade. Аудио- и видеокодеки находятся в Mediaplumber.

В каждом крейте есть `README.md`. Исходный код является документацией: каждый файл начинается с комментария, который объясняет, что он делает.

Лицензия: BSD 3-Clause, см. [LICENSE.md](LICENSE.md).

---

## 中文

### Libs

Cascade 各仓库共享的 crate：我们自行实现的通用库（不依赖任何外部 crate 从零编写），以及 `extras` 基础库（数据文件夹、保险库、哈希、压缩、密码、JSON-RPC 等，不包含任何 AI 功能）。仓库文件夹名为 `Libs`，这是其他仓库路径依赖所使用的名称，因此请将 Libs 克隆到名为 `Libs` 的文件夹中。

| 领域 | Crate |
| --- | --- |
| 基础 | `extras` 及其拆分出的部分（`extras-aes`、`extras-chacha`、`extras-sha2`、`extras-p256`、`extras-x25519`、`extras-ed25519`、`extras-rsa`、`extras-vault`、`extras-store`、`extras-zip`、`extras-flate`、`extras-lz`、`extras-fs` 等），`curvek1`、`saltvault`、`spongehash`、`runeset`、`scratchdir` |
| 语言运行时 | `anyfault`（anyhow）、`errderive`（thiserror）、`marshl` 和 `marshl-json`（serde）、`awsync`（tokio）、`crewpar` 和 `solopar`（rayon）、`argwise`（clap）、`logline`（log）、`timekeep`（chrono）、`ratiolite`、`alignwrap`、`numderive-lite`、`argenum-derive`、`blankderive`、`coldpath`、`profstub` |
| 文本与数据 | `tomlet`（TOML）、`yamlet`（YAML）、`markpull`（Markdown）、`rexa`（正则表达式）、`waylink`（URL）、`pagepdf`（PDF）、`packzip`（ZIP）、`rasterkit`（PNG、JPEG、GIF、WebP 和 BMP 图像） |
| 代码分析 | `parsegrove`（语法树），包含 C、C++、Go、Java、JavaScript、Python、Rust 和 TypeScript 的语法文法，`watasm`（WebAssembly 文本） |
| 系统 | `sysprobe`、`fswatchr`、`mapview`、`dylink`、`ptyport`、`termwire`、`termcanvas`、`winraw`、`cbind`、`gpucompute`、`cmdcheck`、`extras-arduino` |

`typefoundry/` 构建 Cascade 应用所使用的字体。音频和视频编解码器位于 Mediaplumber 中。

每个 crate 都有一个 `README.md`。源代码即文档：每个文件开头都有一段注释，说明该文件的用途。

许可证：BSD 3-Clause，见 [LICENSE.md](LICENSE.md)。

---

## 日本語

### Libs

Cascade のリポジトリが共有するクレートです。外部クレートを使わず、ゼロから書いた汎用ライブラリの独自版と、`extras` 基盤（データフォルダー、ボールト、ハッシュ、圧縮、パスワード、JSON-RPC など。AI は含みません）があります。リポジトリのフォルダー名は `Libs` で、これは他のリポジトリのパス依存関係が使う名前です。Libs は `Libs` という名前のフォルダーに clone してください。

| 領域 | クレート |
| --- | --- |
| 基盤 | `extras` とそこから分離されたパーツ（`extras-aes`、`extras-chacha`、`extras-sha2`、`extras-p256`、`extras-x25519`、`extras-ed25519`、`extras-rsa`、`extras-vault`、`extras-store`、`extras-zip`、`extras-flate`、`extras-lz`、`extras-fs` など）、`curvek1`、`saltvault`、`spongehash`、`runeset`、`scratchdir` |
| 言語ランタイム | `anyfault`（anyhow）、`errderive`（thiserror）、`marshl` と `marshl-json`（serde）、`awsync`（tokio）、`crewpar` と `solopar`（rayon）、`argwise`（clap）、`logline`（log）、`timekeep`（chrono）、`ratiolite`、`alignwrap`、`numderive-lite`、`argenum-derive`、`blankderive`、`coldpath`、`profstub` |
| テキストとデータ | `tomlet`（TOML）、`yamlet`（YAML）、`markpull`（Markdown）、`rexa`（正規表現）、`waylink`（URL）、`pagepdf`（PDF）、`packzip`（ZIP）、`rasterkit`（PNG、JPEG、GIF、WebP、BMP の画像） |
| コード解析 | `parsegrove`（構文木）。C、C++、Go、Java、JavaScript、Python、Rust、TypeScript の文法を含む。`watasm`（WebAssembly のテキスト） |
| システム | `sysprobe`、`fswatchr`、`mapview`、`dylink`、`ptyport`、`termwire`、`termcanvas`、`winraw`、`cbind`、`gpucompute`、`cmdcheck`、`extras-arduino` |

`typefoundry/` は Cascade のアプリで使われるフォントをビルドします。音声と動画のコーデックは Mediaplumber にあります。

各クレートには `README.md` があります。ソースコードがそのままドキュメントです。すべてのファイルは、そのファイルの役割を説明するコメントで始まります。

ライセンス：BSD 3-Clause。詳細は [LICENSE.md](LICENSE.md) を参照してください。
