# SumatRustPDF

**SumatRustPDF** is a fast, lightweight, single-executable document reader for Windows, written in Rust with [GPUI](https://www.gpui.rs/) and a statically linked [MuPDF](https://mupdf.com/). It is inspired by [SumatraPDF](https://github.com/sumatrapdfreader/sumatrapdf).

## Supported formats

| Group | Extensions |
| --- | --- |
| PDF | `.pdf` |
| E-books and XPS | `.epub`, `.fb2`, `.fb2z` / `.fb2.zip`, `.cbz`, `.cbr`, `.mobi`, `.prc`, `.azw`, `.azw3`, `.xps`, `.oxps` |
| Web pages | `.html`, `.htm`, `.xhtml`, `.mhtml`, `.mhtm`, `.mht` |
| Compiled HTML Help | `.chm` |
| Plain text | `.txt`, `.txt.gz`, `.txt.bz2`, `.txt.xz`, `.txt.zst` |
| Markdown | `.md`, `.markdown`, `.mkd` |
| Vector graphics | `.svg`, `.svgz`, `.wmf`, `.emf` |

## Features

- **MOBI e-books** (`.mobi`, `.prc`, `.azw`) with embedded images and a table of contents built from headings. DRM-protected files show a clear error.
- **Compressed FictionBook** (`.fb2z`, `.fb2.zip`): the `.fb2` inside the ZIP archive is extracted and opened with the native FB2 handler. Plain `.zip` files are not treated as documents.
- **DRM-free Kindle KF8** (`.azw3`), including standalone KF8 and joint MOBI6+KF8 files: skeletons and fragments are rebuilt, and embedded images, CSS flows, cover, and table of contents are kept. DRM-protected files show a clear error.
- `.fb2z`, `.fb2.zip` and `.azw3` can be opened from Open, drag-and-drop, and the command line, but are not registered in the per-user (HKCU) file associations.
- **Compressed plain text** (`.txt.gz`, `.txt.bz2`, `.txt.xz`, `.txt.zst`): decompressed in memory with pure-Rust decoders and shown exactly like `.txt` (same encoding detection, Persian RTL, and font choices). They can be opened from Open, drag-and-drop, and the command line, but are not registered in the per-user (HKCU) file associations, so existing archive associations (7-Zip, WinRAR, ...) are left untouched. Plain `.gz`, `.bz2`, `.xz`, and `.zst` archives are not treated as documents.
- **CBR comics** (`.cbr`, RAR archives) with pages in natural order (`page2` before `page10`).
- **Single standalone `.exe`** (about 22 MB) with no third-party DLLs. No administrator rights are required.
- **Categorized Settings** (Appearance, Fonts, System) with theme, accent, page color, and file-association controls.
- **UI Zoom** (Appearance, 50% to 200% in 5% steps, with presets) scales the interface chrome in both the standalone app and the Visual Studio extension. Document page zoom is independent, and each mode stores its own UI Zoom.
- **Embedded Persian fonts** (Vazirmatn, Sahel, Estedad, Gandom) so Persian/Arabic text renders in the UI and in reflowable documents (HTML, EPUB, CHM, MOBI, MHTML, FB2, TXT, Markdown). Optional Persian and English font overrides apply only to those reflowable formats.
- **Dark and Light app themes**, plus **14 accent colors** that adapt to the active theme (lighter on Dark, darker on Light).
- **5 page color modes**: Original, Light, Dark (keeps image colors), Sepia, and Calculator.
- **Multi-tab custom titlebar** with soft shadows on menus and dropdowns.
- **Resizable sidebar** with Contents (table of contents) and page Thumbnails.
- **Mouse-draggable scrollbar**, including click-to-jump on the track.
- **Continuous** and **Single-page** view modes, zoom presets, fit width / fit page, and rotation.
- **Full-text search** (`Ctrl+F`) and a **Command Palette** (`Ctrl+K`).
- **Native Windows printing** (`Ctrl+P`) through GDI.
- **Drag-and-drop** to open documents, and support for **password-protected PDFs**.
- **Single-instance mode**: opening another document reuses the running window. Use `/newwindow` to force a separate window.
- **Per-user file associations** (`HKCU`, no admin rights) and a Windows taskbar **Jump List**.
- Mouse wheel scrolling and `Ctrl` + wheel zoom are ignored while a menu, dropdown, or dialog is open.

## Download

Download `SumatRustPDF.exe` from the [GitHub Releases](https://github.com/mehran-ghanizadeh/SumatRustPDF/releases) page and run it. Nothing needs to be installed.

### Command line

```text
SumatRustPDF.exe [options] [file ...]

  /newwindow     Open in a new window instead of the running instance
  /print         Print the document
  /register      Register per-user file associations
  /unregister    Remove per-user file associations
```

## Building from source (Windows)

### Prerequisites

- [Rust](https://rustup.rs/) (stable, edition 2024) with the MSVC toolchain
- Visual Studio Build Tools with the C++ workload and a Windows SDK (needed to compile MuPDF)
- LLVM / `libclang.dll` (needed by `bindgen` when building the MuPDF bindings)

### Build

1. Clone the repository:

   ```powershell
   git clone https://github.com/mehran-ghanizadeh/SumatRustPDF.git
   cd SumatRustPDF
   ```

2. Copy the example Cargo configuration and edit the paths for your machine:

   ```powershell
   copy .cargo\config.toml.example .cargo\config.toml
   ```

   - `LIBCLANG_PATH`: folder that contains `libclang.dll`.
   - `target-dir`: optional; where build artifacts are written.
   - `MUPDF_MSVC_PLATFORM_TOOLSET`: MSVC platform toolset used to build MuPDF (for example `"v145"`).
   - `BINDGEN_EXTRA_CLANG_ARGS`: include paths for the MSVC and Windows SDK headers. Adjust the Visual Studio and SDK versions to match your installation.

   `.cargo/config.toml` is ignored by git, so your local paths stay on your machine.

3. Build and test:

   ```powershell
   cargo build --release
   cargo test --workspace
   ```

   The executable is written to `target\release\SumatRustPDF.exe` (or to your configured `target-dir`).

## Visual Studio Extension (VSIX)

SumatRustPDF can also run inside Visual Studio 2022 and Visual Studio 18 Insiders (`[17.0,19.0)`, `amd64`) as a dockable tool window (**View → SumatRustPDF** or **View → Other Windows → SumatRustPDF**):

- **Live Visual Studio theme sync:** automatically matches Visual Studio's active theme colors (`bg`, `fg`, `accent`) at launch and updates live over Named Pipe IPC whenever Visual Studio's theme changes. Standalone Theme and Accent controls are hidden in Settings while embedded.
- **Isolated storage:** embedded instances keep their settings, recent files, and reading sessions under `%APPDATA%\SumatRustPDF\embedded\` and never collide with standalone `SumatRustPDF.exe` instances.
- **Per-user install:** double-click `SumatRustPDF.vsix` from [GitHub Releases](https://github.com/mehran-ghanizadeh/SumatRustPDF/releases) — no administrator rights required.

### Building the VSIX

```powershell
cargo build --release
copy target\release\SumatRustPDF.exe vsix\SumatRustPDF.Vsix\App\SumatRustPDF.exe
& "C:\Program Files\Microsoft Visual Studio\18\Insiders\MSBuild\Current\Bin\MSBuild.exe" vsix\SumatRustPDF.Vsix\SumatRustPDF.Vsix.csproj /restore /p:Configuration=Release
```

The packaged extension is written to `vsix\SumatRustPDF.Vsix\bin\Release\net472\SumatRustPDF.Vsix.vsix`.

## Workspace crates

| Crate | Purpose |
| --- | --- |
| `sumatrust-core` | Shared models, layout and zoom math, color modes, settings and session persistence, command-line parsing, supported formats |
| `sumatrust-engine` | MuPDF document engine: opening, rendering, text search, links, outline, and converters for HTML, MHTML, CHM, TXT, MOBI, and CBR |
| `sumatrust-win` | Windows integration: single instance, per-user file associations, Jump List, printing, app identity |
| `sumatrust-ui` | GPUI user interface: titlebar and tabs, toolbar, sidebar, viewport and scrollbar, find bar, Command Palette, settings, themes |
| `sumatrust-app` | Application entry point and embedded Windows resources |

## License

No license file is included yet.
