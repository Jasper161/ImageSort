# Project map

Start with the behavior you want to change and open the files in that row. Rust paths in the table are relative to [`Source/src/`](../Source/src/).

| Task | Start with | Follow when needed |
| --- | --- | --- |
| Startup, window lifecycle, settings and routing | `main.rs`, `app.rs` | `app/settings.rs`, `app/title_bar.rs`, `app/tests.rs` |
| Folder selection, drag-and-drop or desktop file actions | `app/folder_picker.rs`, `app/folder_drop.rs`, `app/photo_actions.rs` | `app/folder_drop/wayland.rs`, `macos.m`, `import/destination.rs` for safe exports |
| Review controls, selection, search or gallery | `app/session.rs`, `app/session/review.rs`, `app/gallery.rs` | `app/session/` feature modules and `app/session/tests.rs` |
| Source scanning, pairing or removable media | `workers.rs`, `catalog.rs`, `source/` | `source_io.rs` for access priority and leases, `import/coordinator.rs` for reconnect and release |
| Preview scheduling, decoding or cache | `browse.rs`, `preview.rs`, `preview_disk.rs` | `app/session/preview.rs` for textures, `viewer.rs` for viewport geometry, `preview/camera_raw.rs` for RAW decoding, `browse/tests.rs` and `preview/tests.rs` |
| Transfer controls and status | `app/transfers.rs` | `import/mod.rs` for commands and events, `app.rs` for event routing |
| Import acceptance, restart, retry or undo | `import/coordinator.rs`, `import/model.rs` | `import/journal.rs` for durable state, `import/transfer.rs` for execution, `import/destination*.rs` for filesystem operations, `import/tests.rs` for recovery coverage |
| Styles, keyboard shortcuts and translations | `ui.rs`, `theme.rs`, `shortcuts.rs`, `language.rs` | The relevant `app/` module and its layout tests |

The Rust package and lockfile are in [`Source/`](../Source/). [`Source/assets/`](../Source/assets/) holds the embedded icon and font plus installer metadata. [`Source/vendor/`](../Source/vendor/) contains patched dependencies. Read their `IMAGESORT.md` before changing the RAW decoder or Wayland clipboard integration.

[Workflows](../.github/workflows/) define CI and release checks. [Scripts](../scripts/) hold platform packaging and test helpers. The [development guide](development.md) explains how to run them.

Use the [architecture guide](architecture.adoc) for data flow and invariants and the [user guide](user-guide.md) for expected behavior.
