// Small building blocks: modal sheet, toasts, spinner.
import { ErrorBoundary, For, Show, createEffect, createRoot, createSignal, on, onCleanup, onMount, type JSX, type Resource } from "solid-js";
import { Icon } from "./icons";
import { plural, t } from "./i18n";

/** One choice among a few, as buttons side by side. Labels are English keys. */
export function Seg<T extends string>(props: { value: T; options: { v: T; label: string }[]; label: string; onChange: (v: T) => void }) {
  return (
    <div class="seg" role="group" aria-label={t(props.label)}>
      <For each={props.options}>
        {(o) => (
          <button type="button" aria-pressed={props.value === o.v} onClick={() => props.onChange(o.v)}>
            {t(o.label)}
          </button>
        )}
      </For>
    </div>
  );
}

/** A menu or popover that closes like any other: a click outside it, Escape, or the window
 *  losing focus. Call during a component's setup; `box` is the element holding the trigger and the menu. */
export function dismissable(box: () => HTMLElement | undefined, open: () => boolean, close: () => void) {
  const onDown = (e: PointerEvent) => {
    const b = box();
    if (open() && b && !b.contains(e.target as Node)) close();
  };
  const onKey = (e: KeyboardEvent) => {
    // The Escape is the menu's: what is behind it (a screen that closes on Escape) never sees it.
    if (open() && e.key === "Escape") {
      e.preventDefault();
      close();
    }
  };
  const onBlur = () => open() && close();
  document.addEventListener("pointerdown", onDown, true);
  document.addEventListener("keydown", onKey, true);
  window.addEventListener("blur", onBlur);
  onCleanup(() => {
    document.removeEventListener("pointerdown", onDown, true);
    document.removeEventListener("keydown", onKey, true);
    window.removeEventListener("blur", onBlur);
  });
}

export function Spinner() {
  return <span class="spinner" role="status" aria-label={t("Working")} />;
}

/** Tooltips for any element with `data-tip` (beside the nav rail, below or above elsewhere): one floating label, placed in the window (never
 *  clipped by a scrolling list), after a short hover or at once on keyboard focus. Install once. */
let tipsInstalled = false;
export function installTips() {
  if (tipsInstalled) return;
  tipsInstalled = true;
  const tip = document.createElement("div");
  tip.className = "tip";
  tip.setAttribute("role", "tooltip");
  document.body.append(tip);
  let timer = 0;
  let on: HTMLElement | null = null;
  const show = (el: HTMLElement) => {
    const text = el.dataset.tip;
    if (!text || !el.isConnected) return;
    // Inside a modal dialog (a sheet, the image viewer) the tip goes with it into the top layer.
    const host = el.closest("dialog[open]") ?? document.body;
    if (tip.parentElement !== host) host.append(tip);
    tip.textContent = text;
    tip.dataset.on = "";
    const r = el.getBoundingClientRect();
    const side = el.classList.contains("navrail-item") || el.classList.contains("rail-btn");
    if (side) tip.dataset.side = "";
    else delete tip.dataset.side;
    const w = tip.offsetWidth;
    const h = tip.offsetHeight;
    if (side) {
      tip.style.left = `${r.right + 8}px`;
      tip.style.top = `${r.top + r.height / 2 - h / 2}px`;
      return;
    }
    const below = r.bottom + 6 + h <= window.innerHeight;
    const x = Math.min(Math.max(8, r.left + r.width / 2 - w / 2), window.innerWidth - w - 8);
    tip.style.left = `${x}px`;
    tip.style.top = `${below ? r.bottom + 6 : r.top - 6 - h}px`;
  };
  const hide = () => {
    window.clearTimeout(timer);
    on = null;
    delete tip.dataset.on;
  };
  document.addEventListener("pointerover", (e) => {
    const el = (e.target as Element | null)?.closest?.<HTMLElement>("[data-tip]") ?? null;
    if (el === on) return;
    hide();
    if (!el) return;
    on = el;
    timer = window.setTimeout(() => on === el && show(el), 350);
  });
  document.addEventListener("focusin", (e) => {
    const el = (e.target as Element | null)?.closest?.<HTMLElement>("[data-tip]") ?? null;
    hide();
    if (el?.matches(":focus-visible")) (on = el), show(el);
  });
  for (const ev of ["pointerdown", "scroll", "blur", "focusout"] as const) window.addEventListener(ev, hide, true);
}

/** Native <dialog>: Escape and focus trapping come free; a click outside closes it too. Unmount
 * it to close. With `dirty`, the first Escape or outside click only warns (the edits stay); a
 * second one within a few seconds discards them. */
export function Sheet(props: {
  title: string;
  wide?: boolean;
  /** Extra class on the dialog, for a sheet with a layout of its own. */
  class?: string;
  /** Replaces the plain title in the head. */
  head?: JSX.Element;
  onClose: () => void;
  /** Unsaved edits: closing asks for a second Escape or click. */
  dirty?: () => boolean;
  children: JSX.Element;
  foot: JSX.Element;
}) {
  let ref!: HTMLDialogElement;
  let warned = 0;
  onMount(() => ref.showModal());
  const leave = () => {
    if (props.dirty?.() && Date.now() - warned > 4000) {
      warned = Date.now();
      toast({ tone: "info", title: t("You have unsaved changes"), body: t("Save them, or press Escape (or click outside) again to discard.") }, 4000);
      return;
    }
    props.onClose();
  };
  // Outside = both the press and the release fall outside the sheet's box (a text selection
  // dragged out of a field does not close it).
  const outside = (e: PointerEvent) => {
    const r = ref.getBoundingClientRect();
    return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
  };
  let downOutside = false;
  return (
    <dialog
      ref={ref}
      class={`${props.wide ? "sheet sheet-wide" : "sheet"}${props.class ? ` ${props.class}` : ""}`}
      aria-label={props.title}
      onCancel={(e) => {
        e.preventDefault();
        leave();
      }}
      onPointerDown={(e) => (downOutside = e.target === ref && outside(e))}
      onPointerUp={(e) => {
        if (downOutside && e.target === ref && outside(e)) leave();
        downOutside = false;
      }}
    >
      <div class="sheet-head">{props.head ?? <h2>{props.title}</h2>}</div>
      <div class="sheet-body">{props.children}</div>
      <div class="sheet-foot">{props.foot}</div>
    </dialog>
  );
}

/** A log that follows its newest line while you are at its end, and stays where you put it once
 *  you scroll up to read. Intent counts before position: a wheel or key moving up lets go at
 *  once, so a scroll to the end already scheduled for the line that just came cannot pull you
 *  back, and the end is checked when that scroll runs, not when it was asked for. */
export function tailFollower(slack = 32) {
  let el: HTMLElement | undefined;
  // Whether the log follows its end; a signal, so a "Jump to present" can show while it does not.
  const [stick, setStick] = createSignal(true);
  // A scroll we made ourselves (to the end) says nothing about where you want to be.
  let ours = false;
  const atEnd = (e: HTMLElement) => e.scrollHeight - e.scrollTop - e.clientHeight < slack;
  const toEnd = () => {
    if (!el) return;
    ours = true;
    el.scrollTop = el.scrollHeight;
    requestAnimationFrame(() => (ours = false));
  };
  return {
    ref(node: HTMLElement) {
      el = node;
      node.addEventListener("scroll", () => !ours && setStick(atEnd(node)), { passive: true });
      node.addEventListener("wheel", (e) => e.deltaY < 0 && ((ours = false), setStick(false)), { passive: true });
      node.addEventListener("keydown", (e) => ["ArrowUp", "PageUp", "Home"].includes(e.key) && ((ours = false), setStick(false)));
    },
    /** Whether it follows the end now (false once you scrolled up to read). */
    following: stick,
    /** New lines came: back to the end, if you are still following when the frame is drawn. */
    follow() {
      requestAnimationFrame(() => stick() && toEnd());
    },
    /** Another log in the same box (another session), or "Jump to present": follow from the end. */
    restart() {
      setStick(true);
      this.follow();
    },
  };
}

/** Whether a key press belongs to what has focus rather than to a screen's shortcuts: any text
 *  field, a select, editable content or a terminal, and Enter or Space on a button or link. */
export function ownsKey(e: KeyboardEvent): boolean {
  const el = e.target;
  if (!(el instanceof HTMLElement)) return false;
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement) return true;
  if (el.isContentEditable || el.closest(".xterm")) return true;
  return (e.key === "Enter" || e.key === " ") && !!el.closest("button, a[href], [role=button]");
}

/** A resource's value, or undefined while it is failed. Solid throws when a failed resource is
 *  read, and nothing up the tree catches it, so read resources that can fail through this. */
export function ok<T>(r: Resource<T>): T | undefined {
  return r.error ? undefined : r();
}

/** Like `ok`, for `latest`: the last value, kept on screen while a re-read is in flight. */
export function okLatest<T>(r: Resource<T>): T | undefined {
  return r.error ? undefined : r.latest;
}

/** A screen that fails to draw shows why, in its own place, instead of taking the whole app
 *  down with it. It tries again when `resetOn` changes (another tab, another repository) or on
 *  Try again. */
export function ScreenBoundary(props: { resetOn: unknown; children: JSX.Element }) {
  return (
    <ErrorBoundary
      fallback={(err, reset) => {
        createEffect(on(() => props.resetOn, () => reset(), { defer: true }));
        console.error(err);
        return (
          <div class="screen-error">
            <ErrorLine>{t("This screen hit an error: {error}", { error: err instanceof Error ? err.message : String(err) })}</ErrorLine>
            <button type="button" class="btn" onClick={reset}>
              {t("Try again")}
            </button>
          </div>
        );
      }}
    >
      {props.children}
    </ErrorBoundary>
  );
}

export function ErrorLine(props: { children: JSX.Element }) {
  return (
    <div class="error-line" role="alert">
      <Icon name="fail" />
      <div class="selectable">{props.children}</div>
    </div>
  );
}

export interface Toast {
  id: number;
  tone: "done" | "fail" | "info";
  title: string;
  body?: string;
  action?: { label: string; run: () => void };
  /** How many times the same notice came while it was on screen. */
  count?: number;
  /** A notice about one thing that changes: the next one with the same key takes its place. */
  key?: string;
}

/** Toasts on screen at once; the rest wait their turn, their clocks stopped. */
const TOAST_ROOM = 3;

/** How long a notice stays: long enough to read it (about 240 words a minute), at least 4 s, a
 *  failure at least 8 s, one with an action 4 s more, never past 15 s (Material, Sonner, WCAG 2.2.1). */
function readTime(m: Omit<Toast, "id">): number {
  const words = `${m.title} ${m.body ?? ""}`.trim().split(/\s+/).length;
  const floor = m.tone === "fail" ? 8000 : 4000;
  return Math.min(Math.max(floor, 1500 + words * 250) + (m.action ? 4000 : 0), 15000);
}

const [toasts, setToasts] = createSignal<Toast[]>([]);
let nextId = 1;
/** The toasts that stay until answered: only one with an action, which waits on a decision. */
const sticky = new Set<number>();
/** A notice that went (its time ran out, or you closed it) stays quiet for a while when the same
 *  thing is told again, so a failure that repeats on every pass does not flood the screen. */
const QUIET_AFTER_EXPIRY = 60_000;
const QUIET_AFTER_DISMISS = 5 * 60_000;
const quiet = new Map<string, number>();
const said = (m: Omit<Toast, "id">) => `${m.key ?? ""}\u0000${m.tone}\u0000${m.title}\u0000${m.body ?? ""}`;
/** Each passing toast's clock: what is left of its time, and the timer while it runs. */
const clocks = new Map<number, { left: number; since: number; timer: number }>();
/** Clocks stop while the pointer or focus is on the toasts, and while the window is hidden. */
const [held, setHeld] = createSignal(false);
const [hidden, setHidden] = createSignal(typeof document !== "undefined" && document.hidden);
if (typeof document !== "undefined") document.addEventListener("visibilitychange", () => setHidden(document.hidden));

/** The toasts shown: every one that waits on a decision, then the newest passing ones. */
function onScreen(all: Toast[]): Toast[] {
  const stay = all.filter((x) => sticky.has(x.id));
  const passing = all.filter((x) => !sticky.has(x.id));
  const shown = new Set([...stay, ...passing.slice(-Math.max(1, TOAST_ROOM - stay.length))].map((x) => x.id));
  return all.filter((x) => shown.has(x.id));
}

/**
 * Shows a notice at the bottom right. `ms` is how long it stays (by default as long as it takes to
 * read); 0 keeps one with an action until it is answered or dismissed, for anything that waits on
 * a decision. Those are never hidden by newer ones (some carry the only way to an action, such as
 * resuming the merge queue). Without an action every notice passes, failures included. The same
 * notice again while it shows counts up instead of stacking, without starting its time over; told
 * again soon after it went, it stays quiet.
 */
export function toast(msg: Omit<Toast, "id">, ms?: number) {
  if (ms === 0 && !msg.action) ms = undefined;
  const sig = said(msg);
  if (!msg.action && (quiet.get(sig) ?? 0) > Date.now()) return;
  const was = msg.key ? toasts().find((x) => x.key === msg.key) : undefined;
  if (was && said(was) === sig && !msg.action) {
    setToasts((all) => all.map((x) => (x.id === was.id ? { ...x, count: (x.count ?? 1) + 1 } : x)));
    return;
  }
  if (was) {
    // The same thing, told anew: it takes the old one's place and its time starts over.
    const c = clocks.get(was.id);
    if (c) window.clearTimeout(c.timer);
    clocks.delete(was.id);
    sticky.delete(was.id);
    const time = ms ?? readTime(msg);
    if (time === 0) sticky.add(was.id);
    else clocks.set(was.id, { left: time, since: 0, timer: 0 });
    setToasts((all) => all.map((x) => (x.id === was.id ? { ...msg, id: was.id } : x)));
    return;
  }
  const same = toasts().find((x) => !sticky.has(x.id) && x.tone === msg.tone && x.title === msg.title && x.body === msg.body && !x.action && !msg.action);
  if (same) {
    // Counted, not kept longer: a notice repeated on every pass still goes in its time.
    setToasts((all) => [...all.filter((x) => x.id !== same.id), { ...same, count: (same.count ?? 1) + 1 }]);
    return;
  }
  const id = nextId++;
  const time = ms ?? readTime(msg);
  if (time === 0) sticky.add(id);
  else clocks.set(id, { left: time, since: 0, timer: 0 });
  setToasts((all) => [...all, { ...msg, id }]);
}

/** Whether a notice with this key is still there (on screen or waiting its turn). */
export const toastShown = (key: string) => toasts().some((x) => x.key === key);

/** Takes away the notice with this key, when what it told is on screen anyway. */
export function dropToast(key: string) {
  const x = toasts().find((y) => y.key === key);
  if (x) dismiss(x.id, 0);
}

/** `quietFor`: how long the same notice stays quiet after this one goes. */
function dismiss(id: number, quietFor = QUIET_AFTER_DISMISS) {
  const x = toasts().find((y) => y.id === id);
  if (x && quietFor > 0 && !x.action) {
    const now = Date.now();
    for (const [k, until] of quiet) if (until <= now) quiet.delete(k);
    quiet.set(said(x), now + quietFor);
  }
  sticky.delete(id);
  const c = clocks.get(id);
  if (c) window.clearTimeout(c.timer);
  clocks.delete(id);
  setToasts((all) => all.filter((x) => x.id !== id));
}

/** Runs the clocks of the toasts on screen, and stops the others'. */
createRoot(() =>
  createEffect(() => {
    const run = !held() && !hidden();
    const shown = new Set(onScreen(toasts()).map((x) => x.id));
    const now = Date.now();
    for (const [id, c] of clocks) {
      const go = run && shown.has(id);
      if (go && !c.timer) {
        c.since = now;
        c.timer = window.setTimeout(() => dismiss(id, QUIET_AFTER_EXPIRY), c.left);
      } else if (!go && c.timer) {
        window.clearTimeout(c.timer);
        c.timer = 0;
        c.left = Math.max(1500, c.left - (now - c.since));
      }
    }
  }),
);

export function Toasts() {
  const shown = () => onScreen(toasts());
  const waiting = () => toasts().length - shown().length;
  const clear = () => {
    for (const x of toasts()) dismiss(x.id);
  };
  return (
    <section
      class="toasts"
      aria-label={t("Notifications")}
      onPointerEnter={() => setHeld(true)}
      onPointerLeave={() => setHeld(false)}
      onFocusIn={() => setHeld(true)}
      onFocusOut={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setHeld(false);
      }}
    >
      <Show when={waiting() > 0 || shown().length > 1}>
        <div class="toasts-more">
          <Show when={waiting() > 0}>
            <span>{plural(waiting(), "{n} more", "{n} more")}</span>
          </Show>
          <button type="button" class="link-btn" onClick={clear}>
            {t("Clear all")}
          </button>
        </div>
      </Show>
      <For each={shown()}>
        {(m) => (
          <div class="toast" data-tone={m.tone} role={m.tone === "fail" ? "alert" : "status"}>
            <Icon name={m.tone === "fail" ? "fail" : m.tone === "done" ? "done" : "needs"} />
            <div>
              <div class="toast-title">
                {m.title}
                <Show when={(m.count ?? 1) > 1}>
                  <span class="toast-count">×{m.count}</span>
                </Show>
              </div>
              <Show when={m.body}>
                <div class="toast-body">{m.body}</div>
              </Show>
            </div>
            <div class="row-actions">
              <Show when={m.action}>
                {(a) => (
                  <button
                    type="button"
                    class="btn"
                    onClick={() => {
                      dismiss(m.id);
                      a().run();
                    }}
                  >
                    {a().label}
                  </button>
                )}
              </Show>
              <button type="button" class="btn btn-ghost btn-icon" aria-label={t("Dismiss")} onClick={() => dismiss(m.id)}>
                <Icon name="close" small />
              </button>
            </div>
          </div>
        )}
      </For>
    </section>
  );
}
