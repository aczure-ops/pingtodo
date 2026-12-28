/**
 * Lightweight cross-platform OS detection & display helpers for macOS, Windows, and Linux.
 */

export const isMac: boolean =
  typeof navigator !== "undefined" &&
  /Mac|iPhone|iPad|iPod/i.test(navigator.userAgent);

export const isWindows: boolean =
  typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

/** Default global shortcut accelerator for the current OS. */
export const defaultGlobalShortcut: string = isMac
  ? "Alt+Shift+T"
  : "Ctrl+Shift+T";

/** Short label for the native file manager. */
export const fileManagerShortLabel: string = isMac
  ? "访达"
  : isWindows
    ? "资源管理器"
    : "文件管理器";

/** Action label for revealing a file or folder in the native file manager. */
export const revealInFileManagerLabel: string = isMac
  ? "在访达中显示"
  : isWindows
    ? "在资源管理器中显示"
    : "在文件管理器中显示";

/** Platform-appropriate paste shortcut hint ("Cmd+V" on macOS, "Ctrl+V" on Windows/Linux). */
export const pasteShortcutLabel: string = isMac ? "Cmd+V" : "Ctrl+V";

/** Format a Tauri global shortcut accelerator string cleanly for the current OS. */
export function formatShortcutLabel(shortcut: string): string {
  const trimmed = shortcut.trim();
  if (!trimmed) {
    return isMac ? "⌥⇧T" : "Ctrl+Shift+T";
  }
  if (isMac) {
    return trimmed
      .replace(/CommandOrControl\+/gi, "⌘")
      .replace(/CmdOrCtrl\+/gi, "⌘")
      .replace(/(?:Command|Cmd|Super)\+/gi, "⌘")
      .replace(/(?:Control|Ctrl)\+/gi, "⌃")
      .replace(/(?:Alt|Option)\+/gi, "⌥")
      .replace(/Shift\+/gi, "⇧");
  }
  return trimmed
    .replace(/CommandOrControl/gi, "Ctrl")
    .replace(/CmdOrCtrl/gi, "Ctrl")
    .replace(/Option/gi, "Alt");
}
