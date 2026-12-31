# RzPdfEditor

A professional PDF editor for Windows, written in Rust.
Ribbon interface, high-quality PDFium rendering, and native PDF editing —
no browser engine, no English-only UI trade-offs: the whole product
(menus, dialogs, errors) is in English.

![RzPdfEditor start screen](docs/screenshot.png)

## Features

- **View** — PDFium rendering, zoom/fit page/fit width, pan, thumbnail
  sidebar, recent files, drag-and-drop a PDF or image onto the window.
- **Pages** — insert pages from PDF files or images, delete, drag-to-reorder
  thumbnails, rotate, extract pages.
- **Annotate** — highlight, underline, strikeout, squiggly, sticky notes,
  text boxes, freehand ink, shapes, and image stamps. Annotations you
  create *and* ones already in the file can be selected, moved, resized,
  recolored, and text-edited (with undo). They are stored as real PDF
  annotations with appearance streams, so Foxit/Acrobat see them too.
- **Scan** — insert pages directly from a scanner via WIA.
- **Compress** — recompress/downscale images, Flate-compress streams, and
  prune unused objects into a new, smaller file.
- **Passwords** — owner-password protection is stripped on save;
  user-password files prompt for the password (3-attempt limit).
- **Digital signatures** — click-to-place PKCS#12 signing with incremental
  saves, signer/reason/location, multiple signatures, and an edit lock on
  signed documents (with a warned Save-As escape hatch).

## Building from source

Requirements: Windows 10/11 (64-bit), Rust stable.

```powershell
# 1. Provision the PDFium native library into vendor/pdfium/
powershell -ExecutionPolicy Bypass -File scripts/get-pdfium.ps1

# 2. Build (debug launcher is target/debug/RzPdfEditor.exe)
cargo build

# 3. Or produce the packaged release in dist/RzPdfEditor/
#    (exe + pdfium.dll + LICENSES/)
powershell -ExecutionPolicy Bypass -File scripts/package.ps1
```

`cargo test` runs the full test suite (page operations, annotation
create/edit/undo, password flows, and OpenSSL-verified signatures).

## Shortcuts

| Shortcut | Action |
|---|---|
| Ctrl+O / Ctrl+S / Ctrl+Shift+S / Ctrl+W | Open / Save / Save As / Close document |
| Ctrl+Z | Undo annotation change |
| Ctrl+ + / − / 0 | Zoom in / out / reset |
| PgUp / PgDn | Previous / next page |
| Delete | Delete selected annotation |

## Architecture

- **UI:** Slint (ribbon, custom title bar, thumbnail sidebar, canvas)
- **Rendering:** PDFium via `pdfium-render` (`pdfium.dll` bundled)
- **Manipulation:** `lopdf` (pages, annotations, incremental signing)
- **Signing:** hand-encoded CMS detached signatures over the PDF
  ByteRange, PKCS#12 parsing via `p12-keystore`, RSA keys
- **Scanner:** WIA COM API (`windows` crate)

## License

MIT — see [LICENSE](LICENSE). Third-party licenses for bundled
dependencies are in [LICENSES/](LICENSES/).
