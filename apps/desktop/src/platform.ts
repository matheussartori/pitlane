// What differs between macOS and the other desktops: the primary modifier of a shortcut (⌘ on a Mac,
// Ctrl elsewhere) and how its label reads. Mac behaviour is the reference; everything else maps onto it.

export const isMac: boolean = typeof navigator !== "undefined" && /Mac/i.test(`${navigator.platform} ${navigator.userAgent}`);

/** The primary modifier: ⌘ on a Mac, Ctrl elsewhere. */
export function mod(e: KeyboardEvent | MouseEvent): boolean {
  return isMac ? e.metaKey : e.ctrlKey;
}

/** The primary modifier without the other desktop's one (Mac: ⌘ and not Ctrl; elsewhere: Ctrl and not Win/Super). */
export function onlyMod(e: KeyboardEvent | MouseEvent): boolean {
  return isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
}

/** Whether a key is typed into a terminal, where Ctrl+<letter> belongs to the shell. */
export function inTerminal(e: Event): boolean {
  return e.target instanceof Element && !!e.target.closest(".xterm");
}

const GLYPHS: [RegExp, string][] = [
  [/⌘/g, "Ctrl+"],
  [/⌃/g, "Ctrl+"],
  [/⌥/g, "Alt+"],
  [/⇧/g, "Shift+"],
];

function tidy(s: string): string {
  // "Ctrl+-click" reads "Ctrl-click"; a modifier left alone ("⌥ while scrolling") loses its plus.
  return s.replace(/\+(?=-click)/g, "").replace(/\+(?=\s|$)/g, "");
}

/** A shortcut label as this desktop writes it: ⌘K is Ctrl+K off a Mac. */
export function keyLabel(s: string): string {
  if (isMac) return s;
  let out = s;
  for (const [re, to] of GLYPHS) out = out.replace(re, to);
  // "⌃⌘=" and "⇧⌘D" would double a Ctrl+ or put Shift+ first: normalise the order.
  out = out.replace(/(Ctrl\+)+/g, "Ctrl+");
  return tidy(out);
}

/** A label for a key the Terminal screen takes. There Ctrl+<letter> stays the shell's, so off a Mac
 *  the ⌘ keys are Ctrl+Shift+<key>, the ones with ⇧ (split down) add Alt, and ⌥⌘/⌃⌘ arrows follow
 *  termChord. */
export function termKeyLabel(s: string): string {
  if (isMac) return s;
  const out = s
    .replace(/⌥⌘ arrows/g, "Ctrl+Alt+arrows")
    .replace(/⌃⌘ arrows/g, "Ctrl+Shift+Alt+arrows")
    .replace(/⌃⌘=/g, "Ctrl+Shift+Alt+=")
    .replace(/(⇧⌘|⌘⇧)D/g, "Ctrl+Shift+Alt+D")
    .replace(/(⇧⌘|⌘⇧)/g, "Ctrl+Shift+")
    // The font keys (⌘= ⌘- ⌘0) and ⌘-click keep a plain Ctrl.
    .replace(/⌘(?=[\dA-Z\\↑↓↩↵])/g, "Ctrl+Shift+");
  return keyLabel(out);
}

/** What the Terminal screen's key means, in the Mac's terms: the modifiers ⌘ was pressed with.
 *  On a Mac that is the event's own, with ⌘ down. Elsewhere Ctrl alone is the shell's, so the screen
 *  takes Ctrl+Shift+<key> (a Mac's ⌘<key>), Ctrl+Shift+Alt+D / brackets (⌘⇧), Ctrl+Alt+arrows
 *  (⌘⌥ arrows: move between panes), Ctrl+Shift+Alt+arrows and = (⌘⌃: resize, equalise) and the
 *  font keys on Ctrl alone. null: not a key it takes. */
export function termChord(e: KeyboardEvent): { shift: boolean; alt: boolean; ctrl: boolean } | null {
  if (isMac) return e.metaKey ? { shift: e.shiftKey, alt: e.altKey, ctrl: e.ctrlKey } : null;
  if (!e.ctrlKey || e.metaKey) return null;
  const plain = { shift: false, alt: false, ctrl: false };
  const k = e.key.toLowerCase();
  const arrow = e.code.startsWith("Arrow");
  const font = e.code === "Equal" || e.code === "Minus" || e.code === "Digit0" || e.code === "NumpadAdd" || e.code === "NumpadSubtract";
  if (!e.shiftKey && !e.altKey) return font ? plain : null;
  if (!e.shiftKey) return arrow ? { ...plain, alt: true } : null;
  if (!e.altKey) return { ...plain, shift: e.code === "Enter" || k === "u" };
  if (arrow || e.code === "Equal") return { ...plain, ctrl: true };
  return k === "d" || e.code === "BracketLeft" || e.code === "BracketRight" ? { ...plain, shift: true } : null;
}
