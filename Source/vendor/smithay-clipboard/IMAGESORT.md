# Smithay Clipboard 0.7.3

This MIT-licensed copy extends the existing Wayland clipboard worker with PNG selections and incoming file drops. ImageSort shares eframe's worker so each seat has one data device for both text and image clipboard operations and drag-and-drop. The workaround can be revisited when the windowing dependencies expose both operations on a shared data device.
