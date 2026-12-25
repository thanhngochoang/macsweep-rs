// Pure logic behind the screens.
import type { Analysis, InstalledApp, LensEntry, LensFolder, Safety, ScanItem } from "./types";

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

// ---- Folder Lens ----
// `path` holds the selected name in each column. If the last one is a folder, it is open in one
// more column to the right. `picked` holds every name selected in the last column of `path`, and
// `anchor` is where a Shift selection starts. Several picked names open no further column.

export interface LensSelection { path: string[]; picked: string[]; anchor: string }
export type PickMode = "one" | "range" | "toggle";

export function openPath(path: string[]): LensSelection {
  const name = path[path.length - 1];
  return { path, picked: path.length ? [name] : [], anchor: name ?? "" };
}

/** Selects `name` in the column of folder `parent`, whose names are listed in their shown order. */
export function pick(sel: LensSelection, parent: string[], name: string, mode: PickMode, shown: string[]): LensSelection {
  const path = [...parent, name];
  const sameColumn = sel.path.length > 0 && lensKey(sel.path.slice(0, -1)) === lensKey(parent);
  if (mode === "one" || !sameColumn) return openPath(path);
  if (mode === "range") {
    const [from, to] = [shown.indexOf(sel.anchor), shown.indexOf(name)].sort((a, b) => a - b);
    return from < 0 ? openPath(path) : { path, picked: shown.slice(from, to + 1), anchor: sel.anchor };
  }
  if (!sel.picked.includes(name)) return { path, picked: [...sel.picked, name], anchor: name };
  const picked = sel.picked.filter((n) => n !== name);
  if (!picked.length) return sel;
  const last = picked[picked.length - 1];
  return { path: [...parent, last], picked, anchor: last };
}

/** Steps back to the deepest folder that still exists, after a deletion or a new scan. */
export function trimSelection(sel: LensSelection, folders: LensFolders): LensSelection {
  const has = (i: number, name: string) => {
    const folder = folders[lensKey(sel.path.slice(0, i))];
    return !folder || folder.entries.some((e) => e.name === name);
  };
  const end = sel.path.length - 1;
  const picked = sel.picked.filter((n) => has(end, n));
  const gone = sel.path.findIndex((name, i) => !has(i, name));
  if (gone >= 0) return openPath(sel.path.slice(0, gone));
  return picked.length === sel.picked.length ? sel : { ...sel, picked };
}

export type LensSort = "size" | "name";
export type LensFolders = Record<string, LensFolder>;

export const lensKey = (names: string[]) => names.join("/");

export function sortEntries(entries: LensEntry[], sort: LensSort) {
  return sort === "size"
    ? entries // already largest first
    : [...entries].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
}

const kindOf = (path: string[], folders: LensFolders) =>
  folders[lensKey(path.slice(0, -1))]?.entries.find((e) => e.name === path[path.length - 1])?.kind;

/** The folders shown as columns, from the disk root on. */
export function lensColumns({ path, picked }: LensSelection, folders: LensFolders): string[][] {
  const open = picked.length > 1 || (path.length > 0 && kindOf(path, folders) === "file") ? path.length : path.length + 1;
  return Array.from({ length: open }, (_, i) => path.slice(0, i));
}

export const shownNames = (folder: string[], folders: LensFolders, sort: LensSort) =>
  sortEntries(folders[lensKey(folder)]?.entries ?? [], sort).map((e) => e.name);

/** What "Copy path" puts on the clipboard. */
export const copiedPaths = (folder: string[], names: string[]) =>
  names.length ? names.map((name) => `/${[...folder, name].join("/")}`).join("\n") : `/${folder.join("/")}`;

export function moveLens(path: string[], key: string, folders: LensFolders, sort: LensSort): string[] {
  const names = (parent: string[]) => shownNames(parent, folders, sort);
  const parent = path.slice(0, -1);
  if (key === "ArrowLeft") return parent.length ? parent : path;
  if (key === "ArrowRight" || path.length === 0) {
    if (path.length && kindOf(path, folders) !== "folder") return path;
    const first = names(path)[0];
    return first === undefined ? path : [...path, first];
  }
  const siblings = names(parent);
  const at = siblings.indexOf(path[path.length - 1]);
  const to = key === "ArrowUp" ? at - 1 : at + 1;
  return siblings[to] === undefined ? path : [...parent, siblings[to]];
}
