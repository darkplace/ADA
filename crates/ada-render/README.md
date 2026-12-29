# ada-render

```sh
ada-render scene.html ./frames --fps 30 --frames 90 --width 1920 --height 1080 --start 0
```

The helper renders HTML offscreen to a PNG sequence (or PDF) and supports Linux, macOS and
Windows with a native backend per platform:

- **Linux**: GTK 3.24 and WebKitGTK 4.1 (WebKit 2.40 or later), discovered at build time
  through `pkg-config`. It needs the corresponding shared libraries and a GTK-compatible
  display at runtime.
- **macOS**: AppKit and WKWebView (plus Foundation/WebKit) from the system, compiled with the
  Objective-C runtime; no GTK and no `pkg-config`.
- **Windows**: the system WebView2 runtime via `webview2-com`/`windows`, built with the MSVC
  toolchain (links `WebView2LoaderStatic.lib`).

The output viewport defaults to 1920 × 1080.

Set `window.__ready = true` when the composition is ready. Implement `window.__setFrame(n)`
to set the composition's state for frame `n`. It can return a promise. The helper exposes the
requested output rate as `window.__fps` from document start and waits for a paint opportunity
after each call. `--start` defaults to 0 and affects the composition index. Output numbering
always begins at `frame-0001.png`. Each saved PNG produces a `frame N/M` line on stdout.

ADA accepts an HTML file in the project and stores each completed job in its own directory under
`assets/renders/`. PNG exports return the sequence directory. WebM exports retain the sequence
and return the path to `render.webm`. WebM needs a system `ffmpeg` on `PATH` with `libvpx-vp9`.

## Third-party notices

- **WebKitGTK** (Linux) is dynamically linked from the system. WebKit includes code under the
  GNU Library General Public License and BSD-style terms. The
  [LGPL 2.0](licenses/LGPL-2.0.txt), [LGPL 2.1](licenses/LGPL-2.1.txt) and
  [WebKit BSD notice](licenses/WebKit-BSD.txt) are included here. The system WebKitGTK
  distribution carries notices for its version and bundled components.
  [WebKit license notices](https://webkit.org/licensing-webkit/)
- **macOS system frameworks** (AppKit, WebKit/WKWebView, Foundation) are provided by macOS and
  are governed by Apple's system terms; no third-party code is bundled for them.
- **Windows WebView2** is provided by the system WebView2 runtime and governed by its own
  distribution terms; the build links the WebView2 loader from `webview2-com`/`windows`.
- **FFmpeg** is invoked as a separate system executable with the `libvpx-vp9` encoder.
  FFmpeg is available under [LGPL 2.1 or later](licenses/LGPL-2.1.txt). The system binary's
  license depends on its build configuration. The ADA package includes the render helper and
  these notices. [FFmpeg license terms](https://ffmpeg.org/legal.html)
