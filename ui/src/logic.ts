// Pure logic behind the screens.
import type { Analysis, InstalledApp, LensEntry, Safety, ScanItem } from "./types";

export type Filter = "all" | "safe" | "review" | "stale";
export type ItemSort = "size" | "oldest" | "safest";
export type AppSort = "size" | "oldest" | "name";
export type Choices = Record<string, boolean>;

export const isStale = (item: ScanItem, days: number) => (item.days_since_used ?? -1) >= days;
export const isInUse = (item: ScanItem) => item.active_processes.length > 0;
const variant = (item: ScanItem) =>
  typeof item.action === "string" ? item.action : Object.keys(item.action)[0];
export const isSystemManaged = (item: ScanItem) => variant(item) === "SipManaged" || item.is_sip_restricted;

/** The normal clean path refuses the other kinds: they need Force Delete or System Settings. */
export const canClean = (item: ScanItem) => !["AdminForceRemove", "SipManaged"].includes(variant(item));

/** `choices` holds what the user ticked or unticked, so it survives rescans. */
export const isSelected = (item: ScanItem, choices: Choices, queued: Set<string>) =>
  canClean(item) && !queued.has(`item:${item.id}`) && (choices[item.id] ?? item.selected);

/** Ticks exactly the items that are safe to remove without a second look. */
export function selectSafe(items: ScanItem[], protectActive: boolean): Choices {
  return Object.fromEntries(
    items.map((i) => [
      i.id,
      i.safety === "Safe" && !i.requires_admin && !i.is_sip_restricted && !(protectActive && isInUse(i)),
    ]),
  );
}

const SAFETY_ORDER: Record<Safety, number> = { Safe: 0, Review: 1, Caution: 2 };

export function visibleItems(items: ScanItem[], filter: Filter, search: string, sort: ItemSort, staleDays: number) {
  const q = search.trim().toLowerCase();
  const bySize = (a: ScanItem, b: ScanItem) => b.size_bytes - a.size_bytes;
  return items
    .filter((i) => {
      if (filter === "safe" && i.safety !== "Safe") return false;
      if (filter === "review" && i.safety === "Safe") return false;
      if (filter === "stale" && !isStale(i, staleDays)) return false;
      return !q || [i.name, i.display_path, i.used_by_summary].some((s) => s.toLowerCase().includes(q));
    })
    .sort((a, b) => {
      if (sort === "oldest") return (b.days_since_used ?? 0) - (a.days_since_used ?? 0) || bySize(a, b);
      if (sort === "safest") return SAFETY_ORDER[a.safety] - SAFETY_ORDER[b.safety] || bySize(a, b);
      return bySize(a, b);
    });
}

export const sum = <T>(list: T[], value: (item: T) => number) => list.reduce((n, i) => n + value(i), 0);
export const appSize = (app: InstalledApp) => app.app_size_bytes + sum(app.related, (r) => r.size_bytes);

export function visibleApps(apps: InstalledApp[], search: string, sort: AppSort) {
  const q = search.trim().toLowerCase();
  return apps
    .filter((a) => !q || a.name.toLowerCase().includes(q) || a.bundle_id.toLowerCase().includes(q))
    .sort((a, b) => {
      if (sort === "name") return a.name.localeCompare(b.name);
      if (sort === "oldest") return (b.last_used_days ?? 0) - (a.last_used_days ?? 0);
      return appSize(b) - appSize(a);
    });
}

const VERDICT_ORDER = { JunkSafeDelete: 0, ReviewNeeded: 1, KeepInUse: 2 };
export const byVerdict = (a: Analysis, b: Analysis) => VERDICT_ORDER[a.verdict] - VERDICT_ORDER[b.verdict];

// ---- Space Lens ----
// Shows one folder at a time.

export interface LensView {
  folder: string[];
  /** Ticked entries of `folder`. */
  picked: string[];
  /** The entry the arrow keys are on. */
  cursor: string | null;
  back: string[][];
  forward: string[][];
}
export type LensSort = "size" | "name";

export const LENS_START: LensView = { folder: [], picked: [], cursor: null, back: [], forward: [] };
export const lensKey = (names: string[]) => names.join("/");

/** Shows another folder. Coming back up, the cursor is on the folder the user was in. */
function show(view: LensView, folder: string[], history: Pick<LensView, "back" | "forward">): LensView {
  const inside = view.folder.length > folder.length && folder.every((name, i) => name === view.folder[i]);
  return { folder, picked: [], cursor: inside ? view.folder[folder.length] : null, ...history };
}

export const openFolder = (view: LensView, folder: string[]): LensView =>
  lensKey(folder) === lensKey(view.folder) ? view : show(view, folder, { back: [...view.back, view.folder], forward: [] });

export const goBack = (view: LensView): LensView =>
  !view.back.length ? view
    : show(view, view.back[view.back.length - 1], { back: view.back.slice(0, -1), forward: [view.folder, ...view.forward] });

export const goForward = (view: LensView): LensView =>
  !view.forward.length ? view
    : show(view, view.forward[0], { back: [...view.back, view.folder], forward: view.forward.slice(1) });

/** Replaces a folder that no longer exists by the one it was in. */
export const leaveMissing = (view: LensView): LensView =>
  show(view, view.folder.slice(0, -1), { back: view.back, forward: view.forward });

export const toggle = (view: LensView, name: string): LensView => ({
  ...view, cursor: name, picked: view.picked.includes(name) ? view.picked.filter((n) => n !== name) : [...view.picked, name],
});

/** Ticks everything from the cursor to `name`, in the order shown. */
export function extend(view: LensView, name: string, shown: string[]): LensView {
  const to = shown.indexOf(name);
  const from = view.cursor === null ? to : shown.indexOf(view.cursor);
  const range = shown.slice(Math.min(from < 0 ? to : from, to), Math.max(from, to) + 1);
  return { ...view, cursor: name, picked: [...new Set([...view.picked, ...range])] };
}

/** What an action applies to: the ticked entries, or the one under the cursor. */
export const targets = ({ picked, cursor }: LensView) => (picked.length ? picked : cursor === null ? [] : [cursor]);

/** Drops entries that are gone after a deletion or a new scan. */
export function keepExisting(view: LensView, names: string[]): LensView {
  const exists = new Set(names);
  const picked = view.picked.filter((n) => exists.has(n));
  const cursor = view.cursor !== null && exists.has(view.cursor) ? view.cursor : null;
  return picked.length === view.picked.length && cursor === view.cursor ? view : { ...view, picked, cursor };
}

export function step(cursor: string | null, by: number, shown: string[]): string | null {
  const at = cursor === null ? -1 : shown.indexOf(cursor);
  return shown[at < 0 ? 0 : Math.max(0, Math.min(shown.length - 1, at + by))] ?? null;
}

export function sortEntries(entries: LensEntry[], sort: LensSort) {
  return sort === "size"
    ? entries // already largest first
    : [...entries].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
}

/** What "Copy path" puts on the clipboard. */
export const copiedPaths = (folder: string[], names: string[]) =>
  names.length ? names.map((name) => `/${[...folder, name].join("/")}`).join("\n") : `/${folder.join("/")}`;

export interface Swipe { x: number; y: number; time: number; done: boolean; go: "back" | "forward" | null }
export const SWIPE_START: Swipe = { x: 0, y: 0, time: -Infinity, done: false, go: null };

/**
 * Follows the wheel events of a two-finger swipe. `go` is set once per swipe: macOS keeps sending
 * events for a while after the fingers are up, and those must not turn more pages.
 */
export function trackSwipe(last: Swipe, dx: number, dy: number, time: number): Swipe {
  const s = time - last.time > 180 ? SWIPE_START : last;
  const x = s.x + dx;
  const y = s.y + Math.abs(dy);
  const go = !s.done && Math.abs(x) > 100 && Math.abs(x) > 2 * y ? (x < 0 ? "back" : "forward") : null;
  return { x, y, time, done: s.done || go !== null, go };
}

export interface Sized { id: string; size_bytes: number }
/** `id` is null for the bubble that stands for everything too small to draw. */
export interface Bubble { id: string | null; size_bytes: number; x: number; y: number; r: number }

const MAX_BUBBLES = 24;
/** Of the largest radius. Smaller ones could not be seen or clicked. */
const MIN_RADIUS = 0.07;

/** Lays out things as circles whose area is their size, the largest in the middle. */
export function packBubbles(list: Sized[], width: number, height: number) {
  const entries = [...list].sort((a, b) => b.size_bytes - a.size_bytes);
  const largest = entries[0]?.size_bytes ?? 0;
  const drawn = entries.slice(0, MAX_BUBBLES).filter((e) => e.size_bytes > 0 && e.size_bytes >= largest * MIN_RADIUS ** 2);
  const others = entries.slice(drawn.length);
  const rest = { count: others.length, size_bytes: sum(others, (e) => e.size_bytes) };
  if (!largest || width <= 0 || height <= 0) return { bubbles: [] as Bubble[], rest };

  const radius = (size: number) => Math.sqrt(size / largest);
  const todo: Omit<Bubble, "x" | "y">[] = drawn.map(({ id, size_bytes }) => ({ id, size_bytes, r: radius(size_bytes) }));
  if (rest.size_bytes) todo.push({ id: null, size_bytes: rest.size_bytes, r: Math.max(MIN_RADIUS, radius(rest.size_bytes)) });
  todo.sort((a, b) => b.r - a.r);

  // Each circle goes to the free place nearest to the middle that touches two others.
  const gap = 0.03;
  const placed: Bubble[] = [];
  for (const circle of todo) {
    const [a, b] = placed;
    let best = !a ? { x: 0, y: 0 } : !b ? { x: a.r + circle.r + gap, y: 0 } : null;
    let bestDistance = Infinity;
    for (let i = 0; b && i < placed.length; i++) {
      for (let j = i + 1; j < placed.length; j++) {
        for (const spot of touching(placed[i], placed[j], circle.r + gap)) {
          const distance = Math.hypot(spot.x / width, spot.y / height);
          if (distance < bestDistance && placed.every((p) => Math.hypot(p.x - spot.x, p.y - spot.y) > p.r + circle.r + gap * 0.99)) {
            best = spot;
            bestDistance = distance;
          }
        }
      }
    }
    if (best) placed.push({ ...circle, ...best });
  }

  const left = Math.min(...placed.map((c) => c.x - c.r));
  const right = Math.max(...placed.map((c) => c.x + c.r));
  const top = Math.min(...placed.map((c) => c.y - c.r));
  const bottom = Math.max(...placed.map((c) => c.y + c.r));
  const scale = Math.min(width / (right - left), height / (bottom - top));
  const bubbles = placed.map((c) => ({
    ...c,
    x: width / 2 + (c.x - (left + right) / 2) * scale,
    y: height / 2 + (c.y - (top + bottom) / 2) * scale,
    r: c.r * scale,
  }));
  return { bubbles, rest };
}

/** The two centers from which a circle (its radius plus the gap is `r`) touches both `a` and `b`. */
function touching(a: Bubble, b: Bubble, r: number) {
  const [ra, rb] = [a.r + r, b.r + r];
  const [dx, dy] = [b.x - a.x, b.y - a.y];
  const d = Math.hypot(dx, dy);
  if (d > ra + rb) return [];
  const along = (d * d + ra * ra - rb * rb) / (2 * d);
  const off = Math.sqrt(Math.max(0, ra * ra - along * along));
  const [x, y] = [a.x + (along * dx) / d, a.y + (along * dy) / d];
  return [{ x: x - (off * dy) / d, y: y + (off * dx) / d }, { x: x + (off * dy) / d, y: y - (off * dx) / d }];
}
