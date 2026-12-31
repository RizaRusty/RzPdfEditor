# RzPdfEditor — Manual Smoke Checklist

Run against the packaged build in `dist/RzPdfEditor/` (not `cargo run`).
Check each box; note failures with the exact file used. Items marked
[deferred] were not automatable in the dev environment (see plan ledger
rulings for Tasks 6/8/9/11/13/15) and must be verified by a human here.

## Launch & bundle

- [ ] Launch `dist/RzPdfEditor/RzPdfEditor.exe` from a clean folder with no
      `PDFIUM_LIB_PATH` set — start screen appears (proves bundled
      `pdfium.dll` resolves relative to the exe).
- [ ] Right-click exe → Properties → Details shows Product `RzPdfEditor`,
      FileVersion `0.1.0.0`, Company `RzPdfEditor`; taskbar icon is the
      orange page icon.
- [ ] Start screen is centered; recent files list works (click a recent
      entry reopens it).

## Open & view

- [ ] Open a real-world multi-page PDF (with text/images) via Ctrl+O:
      renders sharp, thumbnails correct, PgUp/PgDn navigate, zoom slider
      and Fit Page/Fit Width work, Ctrl++/Ctrl+-/Ctrl+0 work.
- [ ] Open a Foxit-produced PDF that contains annotations and an existing
      signature: annotations render, title badge shows `Signed` /
      `Signed (self-signed)` as appropriate (Review Focus #3).
- [ ] Open a corrupt/non-PDF file: friendly English error dialog, app and
      any open document unaffected, no crash.
- [ ] At 100% and 150% Windows display scaling: ribbon labels not clipped,
      sidebar legible, canvas handles grabbable.

## Pages [deferred — verify by mouse]

- [ ] Insert a 2-page PDF from file after the current page (count +2).
- [ ] Insert a JPEG/PNG image file (new page shows the image).
- [ ] Drag thumbnail 1 to position 3 (order changes, insertion line shows).
- [ ] Rotate Right rotates the page and its thumbnail.
- [ ] Delete Page asks for confirmation; deleting the last remaining page
      is refused with the "at least one page" message.
- [ ] Extract Page writes a 1-page file that reopens correctly.

## Annotations create [deferred — verify by mouse]

- [ ] Create one of each: Highlight, Underline, Strikeout, Squiggly,
      Sticky Note (dialog), Text Box (dialog), Draw, Rectangle, Line,
      Insert Image stamp. Each appears immediately on the canvas.
- [ ] Save (Ctrl+S), reopen the file in Foxit PDF Editor: every annotation
      is visible there with the right color/text.

## Annotations edit + undo [deferred — verify by mouse]

- [ ] Click a Foxit-created highlight to select it (outline + handles).
- [ ] Drag to move it; drag a corner handle to resize it.
- [ ] Recolor via the Selection swatches; change opacity slider.
- [ ] Edit a FreeText's text (double-click or Edit Text), cycle its font,
      change size with Smaller/Bigger.
- [ ] Delete key removes the selection; Ctrl+Z undoes step by step
      (move, resize, recolor, edit, delete).
- [ ] Save, reopen in Foxit: edits look right (appearance streams).

## Passwords [deferred — verify by mouse]

- [ ] Open `tests/fixtures/owner_locked.pdf`: opens directly, badge shows
      `Protected`.
- [ ] Ctrl+S on it: explanation dialog → Save As unencrypted copy →
      the copy opens in Foxit with no password prompt.
- [ ] Open `tests/fixtures/user_locked.pdf`: password prompt appears;
      wrong password twice shows the inline error; third wrong attempt
      aborts. Reopen, enter `secret`: opens.
- [ ] Cancel at the prompt: previously open document unchanged, no crash.
- [ ] Protect tab → Remove Security on a protected doc runs the same
      unencrypted-copy flow.

## Scanner [deferred — needs physical scanner]

- [ ] Scan IN with no scanner connected: friendly error inside the dialog,
      Scan button disabled, app keeps working.
- [ ] Scan one page at 200 DPI color: page inserted after the current
      page, image upright and legible.
- [ ] Cancel during a Windows scan: error dialog, no blank page inserted.

## Digital signature [deferred — verify by mouse]

- [ ] Generate a test cert: `RzPdfEditor.exe --make-test-pfx C:\Temp\test.pfx`
      (debug builds only; password `testpw`) — or use your own `.pfx`.
- [ ] Protect tab → Sign: drag a field on page 2, fill signer/reason/
      location, browse to the `.pfx`, enter its password → Sign.
      Badge shows `Signed (self-signed)`; signature text visible on page 2.
- [ ] Wrong certificate password: inline error, document unchanged.
- [ ] After signing: annotation/page tools and ribbon page buttons are
      disabled; trying to edit explains the lock.
- [ ] Add Signature again (second signature on page 1): succeeds.
- [ ] Open the signed file in Foxit: both signatures are listed; Foxit
      reports the signature as valid (self-signed trust warning expected).
- [ ] Ctrl+S on the signed doc: validity-lost warning → Save As copy →
      the copy is editable in RzPdfEditor.
- [ ] Sign an encrypted document: forced unprotected-copy flow first.
