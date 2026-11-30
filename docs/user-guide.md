# User guide

Choose a **Source** and a separate **Destination** in ImageSort. **Keep** queues the selected originals for import. **Skip** advances the review, and you can go back and keep a skipped photo later.

Use the sidebar in the folder picker to jump to a drive or a recently used folder. Enter a path at the top or filter the subfolders by name. Double-click a folder to open it. To confirm, select a subfolder or leave the list unselected to use the current folder. When choosing a destination, **New folder** creates a folder inside the current one.

On Windows and X11, you can drag a folder into the window and drop it on **Source** on the left or **Destination** on the right. When only one folder is set, ImageSort highlights the empty side. Dropping onto an occupied side replaces the selected folder.

## Viewer

ImageSort starts maximized with standard window controls.

In the source viewer, **Left** and **Right** mark the current photo as skipped if it has no decision, then move in the corresponding direction. For a photo with a decision, the keys move through the photos. Hold **Shift** with **Left** or **Right** to browse without making a decision. Click a thumbnail or the on-screen navigation arrows to browse. **Undo skip** or **Ctrl+Z** reopens the most recent skip in the current photo format and selects that photo again.

Use the grid icon in the upper left to switch between the grid and single photo view. Both views follow the current order and the **Open only** filter, and keep the same selected photo. In the grid, the arrow keys select a thumbnail. **Enter** or a double-click opens it. Type in the search field at the top or press **Ctrl+F** to look up a filename or the photo number shown in the current view.

Double-click the preview to switch between fit and 100%. Scroll over the image to zoom around the pointer and drag to pan. Press **0** for fit, **1** for one JPEG pixel per physical display pixel, or **F** to toggle fullscreen. **Esc** exits fullscreen.

Each source thumbnail shows its saved review status next to the photo number: a green check means selected for import, amber double chevrons (`>>`) mean skipped, a solid dot means viewed without a decision, and an empty circle means not yet viewed. Hover over a thumbnail or the symbol legend above the filmstrip for an explanation. A check appears once the selection is saved, even if its transfer is still queued. Undoing an import returns the photo to viewed without a decision.

Use the arrow next to **Metadata** to collapse or reopen the panel. The panel shows the selected JPEG and RAW sizes in decimal MB and their bit depths when the file headers provide them. It also shows ISO, aperture, focal length, shutter speed, and other EXIF fields from the JPEG. The viewer can show a histogram of the fit preview.

Right-click the photo to access available file actions. **Copy** puts a decoded JPEG on the clipboard. **Save as…** writes a copy of the selected original. **Show file location** opens the file's location when the source is online.

Open **Imported photos** to browse a thumbnail grid of completed imports, even when the source card is disconnected. Select a photo with the arrow keys and press **Enter**, or double-click it. Use **Back to grid** or **Esc** to return to the overview. If you imported to several destinations, select the folder in the gallery. **Refresh** rechecks the recorded files on disk.

## Settings

Use **Settings → Language** to switch between English and German, or **Settings → Theme** to change the appearance. Select **Apply** to save your changes. **Cancel** or **Esc** discards unsaved changes. Hover over a setting for a short description.

**Settings → Source photo mode** controls which photos appear in the source review.

After scanning a source, ImageSort uses **RAW only** when every recognized photo file is RAW. It uses **Hybrid** when the source contains a JPEG, including the JPEG member of a pair. Choose a different mode in Settings to override this choice for the current source session.

- **Hybrid** shows the JPEG for a pair and keeps both originals together on import. A RAW file without a JPEG gets its own preview.
- **RAW only** shows RAW files and imports the selected RAW original. A JPEG paired with a RAW stays on the card.
- **JPEG only** shows JPEG images and imports the selected JPEG original. A RAW paired with a JPEG stays on the card.

RAW previews use the image embedded by the camera when available and can render the sensor data on supported cameras. Preview availability depends on the camera model, file variant and decode limits. The supported RAW extensions are ARW, CR2, CR3, DNG, NEF, NRW, ORF, PEF, RAF, RW2 and SRW.

**Settings → Memory** offers a RAM-saving mode. It is enabled by default on systems that report at most 8 GiB of physical RAM. A manual choice is saved across restarts. The mode limits the decoded fit-preview cache to 128 MiB or less, reduces the other image caches, and preloads up to eight photos ahead.

## Card sessions

ImageSort restores the last session, including the known catalog, review position, skips, and explicit JPEG/RAW member choices. It also restores the grid or single photo view, the open photo filter, the sort order, and the state of the thumbnail and metadata panels. If the card disconnects, you can continue reviewing local previews and saving decisions. **Keep** records which originals to copy and where to copy them. **Transfers** shows **Queued · waiting for card** until ImageSort can validate the card, files, and recorded destination. Missing or changed files leave a conflict in **Transfers**.

The progress bar shows the percentage of photos with a saved Keep or Skip decision. The status line lists the totals, and hovering over the bar shows how many photos were viewed. Counts apply to the current JPEG/RAW mode and update during offline review.

ImageSort checks the previous source path in the background. If the mount path has changed, use the **Source** picker to locate the original folder. If the recorded volume, folder, or file versions cannot establish a match, the saved session remains offline. Use **New session** to open a different card.

The card status lists local previews and the number of confirmed jobs that still need original data. Once that count reaches zero, select **Release card**. Wait for **ImageSort no longer needs the card**, then eject it through the operating system. **Resume card access** re-enables checks and reads. Files already staged can finish importing after release.

Displayed fit previews can be reopened offline as **Saved snapshot**. A photo you have yet to view may need the original card to load.

## Transfers and recovery

ImageSort copies originals into `JPEG/` and `RAW/` under the chosen destination. If a basename is already present, both members of a pair go into matching collision subfolders. Each queued job retains the destination selected when you kept the photo.

After an interruption, reopen ImageSort and check **Transfers**. Reconnect the card if the job still needs the originals. A crash between creating a temporary file and recording its identity can leave an orphaned `.imagesort-*.part` file. ImageSort preserves that file if it cannot establish ownership.

**Undo** is available for the latest import in the review session and for individual jobs in **Transfers**. After confirmation, ImageSort moves verified published copies to `ImageSort-Undo/` inside their original destination and allows the photo to be reviewed again.

## Local data

| Data | Windows | Linux |
| --- | --- | --- |
| Journal, saved session, and settings | `%LOCALAPPDATA%\ImageSort\import.sqlite3` | `$XDG_STATE_HOME/ImageSort/import.sqlite3` or `~/.local/state/ImageSort/import.sqlite3` |
| Preview cache | `%LOCALAPPDATA%\ImageSort\preview-cache-v1` | `$XDG_CACHE_HOME/ImageSort/preview-cache-v1` or `~/.cache/ImageSort/preview-cache-v1` |
