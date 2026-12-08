# User guide

On the welcome screen, choose a **Source** and a separate **Destination**. ImageSort opens the review workspace when both folders are set. You can also choose **Continue to review** after selecting a source. The **Settings** button is available during setup.

Choose separate folder trees and a supported local destination. Two separate folders on a verified internal volume can share that volume. For a memory card or an unverified source volume, choose a different volume. On Linux, subvolumes on the same Btrfs filesystem count as one volume.

On macOS, choose a local APFS or Mac OS Extended (HFS+) destination. An exFAT camera card can be a source. If macOS has not yet assigned a stable ID to a newly written photo, eject the card normally, reconnect it and rescan.

Use the house icon next to the workflow tabs to reopen the welcome screen. **Back to workspace** returns to the current tab.

**Keep** queues the selected originals for import. **Skip** advances the review, and you can go back and keep a skipped photo later.

Use the sidebar in the folder picker to jump to a drive or a recently used folder. Enter a path at the top or filter the subfolders by name. Double-click a folder to open it. To confirm, select a subfolder or leave the list unselected to use the current folder. When choosing a destination, **New folder** creates a folder inside the current one.

The drive list shows accessible drives and mounts. If you connect a drive or insert a card while the picker is open, use the refresh button to update the list.

On Windows, Linux (X11 and Wayland) and the experimental macOS build, you can drag one folder into the window and drop it on **Source** on the left or **Destination** on the right. When only one folder is set, ImageSort highlights the empty side. Dropping onto an occupied side replaces the selected folder.

Open **Settings → Shortcuts** to change ImageSort's key bindings. Click a binding, press the new keys, and select **Apply**. The reset arrow restores the default for that action. The shortcuts in this guide are the defaults.

Use **Restore defaults** in Settings and confirm **Reset** to restore the general settings and all shortcuts. ImageSort selects the RAM mode again based on installed memory and restores automatic photo mode for the active source.

## Viewer

ImageSort starts maximized by default. Enable **Remember window size** under **Settings → General** to reopen at the last windowed size. Use the buttons in the title bar to minimize, maximize, restore, or close the window. Drag the title bar to move the window, double-click it to toggle maximization, or drag an edge to resize it.

By default, **Left** and **Right** in the source viewer mark an undecided photo as skipped and move to the next or previous photo. Hold **Shift** with **Left** or **Right** to browse without making a decision, or set **Settings → Review → Browse without a decision** for regular navigation. Click a thumbnail or the on-screen navigation arrows to browse. The undo arrow beside **Skip** and **Ctrl+Z** reopen the most recent skip in the current photo format and select that photo again.

Use the grid icon in the upper left to switch between the grid and single photo view. Both views follow the current order and the **Open only** filter, and keep the same selected photo. In the grid, the arrow keys select a thumbnail. **Enter** or a double-click opens it. Type in the search field at the top or press **Ctrl+F** to look up a filename or the photo number shown in the current view.

The zoom controls are in the lower-left corner of the preview. Click the percentage to switch to 100%. Double-click the preview to switch between fit and 100%. Scroll over the image to zoom around the pointer and drag to pan. Press **0** for fit, **1** for one JPEG pixel per physical display pixel, or **F** to toggle fullscreen. **Esc** exits fullscreen.

Each source thumbnail shows its saved review status next to the photo number: a green check means selected for import, amber double chevrons (`>>`) mean skipped, a solid dot means viewed without a decision, and an empty circle means not yet viewed. Hover over a thumbnail or the symbol legend above the filmstrip for an explanation. A check appears once the selection is saved, even if its transfer is still queued. Undoing an import returns the photo to viewed without a decision.

Use the arrow next to **Metadata** to collapse or reopen the panel. The panel shows the selected JPEG and RAW sizes in decimal MB and their bit depths when the file headers provide them. It also shows ISO, aperture, focal length, shutter speed, and other EXIF fields from the JPEG. The viewer can show a histogram of the fit preview.

Right-click a photo to access its file actions. **Copy** puts the decoded JPEG pixels on the system clipboard as an image. On Wayland, ImageSort offers the image as PNG. **Save as…** writes a byte-for-byte copy of the selected original. Choose an unused filename outside the source folder. On Linux, this action uses the system portal file chooser. **Show file location** opens the file's location when the original is available.

Open **Imported photos** to browse a thumbnail grid of completed imports, even when the source card is disconnected. Select a photo with the arrow keys and press **Enter**, or double-click it. Use **Back to grid** or **Esc** to return to the overview. If you imported to several destinations, select the folder in the gallery. **Refresh** rechecks the recorded files on disk.

## Settings

Use **Settings → General → Language** to switch between English and German, or **Settings → Appearance** to change the theme. Select **Apply** to save your changes. **Cancel** or **Esc** discards unsaved changes. Hover over a setting for a short description.

**Settings → General → Source photo mode** controls which photos appear in the source review.

After scanning a source, ImageSort uses **RAW only** when every recognized photo file is RAW. It uses **Hybrid** when the source contains a JPEG, including the JPEG member of a pair. Choose a different mode in Settings to override this choice for the current source session.

- **Hybrid** shows the JPEG for a pair and keeps both originals together on import. A RAW file without a JPEG gets its own preview.
- **RAW only** shows RAW files and imports the selected RAW original. A JPEG paired with a RAW stays on the card.
- **JPEG only** shows JPEG images and imports the selected JPEG original. A RAW paired with a JPEG stays on the card.

RAW previews use the image embedded by the camera when available and can render the sensor data on supported cameras. Preview availability depends on the camera model, file variant and decode limits. The supported RAW extensions are ARW, CR2, CR3, DNG, NEF, NRW, ORF, PEF, RAF, RW2 and SRW.

**Settings → General → Memory** offers a RAM-saving mode. It is enabled by default on systems that report at most 8 GiB of physical RAM. A manual choice is saved across restarts. The mode limits the decoded fit-preview cache to 128 MiB or less, reduces the other image caches, and preloads up to eight photos ahead.

Under **General**, choose whether ImageSort should resume the last session or open Home on startup. The **Disk preview cache** setting shows its usage and offers limits between 512 MiB and 8 GiB. Lowering the limit evicts the oldest previews first, which can make some photos unavailable for offline viewing until you reconnect their source.

## Card sessions

ImageSort restores the last session, including the known catalog, review position, skips, and explicit JPEG/RAW member choices. It also restores the grid or single photo view, the open photo filter, the sort order, and the state of the thumbnail and metadata panels. If the card disconnects, you can continue reviewing local previews and saving decisions. **Keep** records which originals to copy and where to copy them. **Transfers** shows **Queued · waiting for card** until ImageSort can validate the card, files, and recorded destination. Missing or changed files leave a conflict in **Transfers**.

The progress bar shows the percentage of photos with a saved Keep or Skip decision. The status line lists the totals, and hovering over the bar shows how many photos were viewed. Counts apply to the current JPEG/RAW mode and update during offline review.

ImageSort checks the previous source path in the background. If the mount path has changed, use the **Source** picker to locate the original folder. If the recorded volume, folder, or file versions cannot establish a match, the saved session remains offline. Use **New session** to open a different card.

The card status lists local previews and the number of confirmed jobs that still need original data. Once that count reaches zero, select **Release card**. Wait for **ImageSort no longer needs the card**, then eject it through the operating system. **Resume card access** re-enables checks and reads. Files already staged can finish importing after release.

Displayed fit previews can be reopened offline as **Saved snapshot**. A photo you have yet to view may need the original card to load.

## Transfers and recovery

ImageSort copies originals into `JPEG/` and `RAW/` under the chosen destination. If a basename is already present, both members of a pair go into matching collision subfolders. Each queued job retains the destination selected when you kept the photo.

After an interruption, reopen ImageSort and check **Transfers**. Reconnect the card if the job still needs the originals. A crash between creating a temporary file and recording its identity can leave an orphaned `.imagesort-*.part` file. ImageSort preserves that file if it cannot establish ownership.

Use **Undo import** on an individual job in **Transfers**. After confirmation, ImageSort moves verified published copies to `ImageSort-Undo/` inside their original destination and allows the photo to be reviewed again.

## Local data

| Data | Windows | Linux | macOS (experimental) |
| --- | --- | --- | --- |
| Journal, saved session, and settings | `%LOCALAPPDATA%\ImageSort\import.sqlite3` | `$XDG_STATE_HOME/ImageSort/import.sqlite3` or `~/.local/state/ImageSort/import.sqlite3` | `~/Library/Application Support/ImageSort/import.sqlite3` |
| Preview cache | `%LOCALAPPDATA%\ImageSort\preview-cache-v1` | `$XDG_CACHE_HOME/ImageSort/preview-cache-v1` or `~/.cache/ImageSort/preview-cache-v1` | `~/Library/Caches/ImageSort/preview-cache-v1` |
