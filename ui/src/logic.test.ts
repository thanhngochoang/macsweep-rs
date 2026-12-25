import { describe, expect, it } from "vitest";
import { age, bytes, type T } from "./format";
import { canClean, copiedPaths, isSelected, lensColumns, moveLens, openPath, pick, selectSafe, trimSelection, visibleItems, type LensFolders } from "./logic";
import type { LensFolder, ScanItem } from "./types";

const item = (id: string, over: Partial<ScanItem> = {}): ScanItem => ({
  id, name: id, category: "DevCache", safety: "Safe", description_vi: "", description_en: "",
  display_path: `/x/${id}`, size_bytes: 1, file_count: 1, days_since_used: null, used_by_summary: "",
  active_processes: [], top_children: [], action: { RemovePaths: [] }, selected: false,
  requires_admin: false, is_sip_restricted: false, ...over,
});
const running = [{ pid: 1, name: "p", detail: "" }];
const ids = (items: ScanItem[]) => items.map((i) => i.id);

describe("selection", () => {
  it("never ticks what the normal clean path refuses or what is already queued", () => {
    const admin = item("admin", { selected: true, action: { AdminForceRemove: [] } });
    const sip = item("sip", { selected: true, action: { SipManaged: {} } });
    expect([admin, sip].map((i) => isSelected(i, { admin: true, sip: true }, new Set()))).toEqual([false, false]);
    expect(isSelected(item("a", { selected: true }), {}, new Set(["item:a"]))).toBe(false);
    expect(canClean(item("trash", { action: "EmptyTrash" }))).toBe(true);
  });

  it("keeps the user's choice when a rescan suggests something else", () => {
    expect(isSelected(item("a", { selected: true }), { a: false }, new Set())).toBe(false);
    expect(isSelected(item("a", { selected: false }), { a: true }, new Set())).toBe(true);
    expect(isSelected(item("new", { selected: true }), { a: false }, new Set())).toBe(true);
  });

  it("selects safe items only, and protects running ones if asked to", () => {
    const items = [
      item("safe"), item("busy", { active_processes: running }), item("review", { safety: "Review" }),
      item("admin", { requires_admin: true }),
    ];
    expect(selectSafe(items, true)).toEqual({ safe: true, busy: false, review: false, admin: false });
    expect(selectSafe(items, false).busy).toBe(true);
  });
});

it("filters, searches and sorts items", () => {
  const items = [
    item("old", { size_bytes: 1, days_since_used: 90 }), item("big", { size_bytes: 9, safety: "Review" }),
    item("mid", { size_bytes: 5, days_since_used: 3 }),
  ];
  expect(ids(visibleItems(items, "all", "", "size", 30))).toEqual(["big", "mid", "old"]);
  expect(ids(visibleItems(items, "all", "", "oldest", 30))).toEqual(["old", "mid", "big"]);
  expect(ids(visibleItems(items, "all", "", "safest", 30))).toEqual(["mid", "old", "big"]);
  expect(ids(visibleItems(items, "stale", "", "size", 30))).toEqual(["old"]);
  expect(ids(visibleItems(items, "review", "", "size", 30))).toEqual(["big"]);
  expect(ids(visibleItems(items, "all", " X/MID ", "size", 30))).toEqual(["mid"]);
});

describe("Folder Lens", () => {
  it("copies full paths, one per line", () => {
    expect(copiedPaths(["Users", "me"], ["Ảnh cũ", "a.txt"])).toBe("/Users/me/Ảnh cũ\n/Users/me/a.txt");
    expect(copiedPaths([], ["Users"])).toBe("/Users");
    expect(copiedPaths([], [])).toBe("/");
  });

  const folder = (...entries: [string, "folder" | "file"][]): LensFolder => ({
    path: "/", size_bytes: 0, file_count: 0, unreadable: false, not_measured_bytes: 0,
    entries: entries.map(([name, kind], i) => ({ name, kind, size_bytes: 100 - i })),
  });
  const folders: LensFolders = {
    "": folder(["Users", "folder"], ["Apps", "folder"], ["note", "file"]),
    Users: folder(["me", "folder"]),
    "Users/me": folder(),
  };
  const move = (path: string[], key: string, sort: "size" | "name" = "size") => moveLens(path, key, folders, sort);

  it("opens a column for folders but not for files", () => {
    expect(lensColumns(openPath([]), folders)).toEqual([[]]);
    expect(lensColumns(openPath(["Users"]), folders)).toEqual([[], ["Users"]]);
    expect(lensColumns(openPath(["note"]), folders)).toEqual([[]]);
  });

  it("selects a range with Shift and single entries with Cmd", () => {
    const shown = ["a", "b", "c", "d"];
    const b = openPath(["b"]);
    const range = pick(b, [], "d", "range", shown);
    expect(range).toEqual({ path: ["d"], picked: ["b", "c", "d"], anchor: "b" });
    expect(pick(range, [], "a", "range", shown).picked).toEqual(["a", "b"]);
    expect(lensColumns(range, folders)).toEqual([[]]);
    const two = pick(b, [], "d", "toggle", shown);
    expect(two.picked).toEqual(["b", "d"]);
    expect(pick(two, [], "d", "toggle", shown)).toEqual(b);
    expect(pick(b, [], "b", "toggle", shown)).toEqual(b);
    expect(pick(two, [], "a", "one", shown)).toEqual(openPath(["a"]));
    // A selection never spans two columns: what is deleted is always in one visible folder.
    expect(pick(two, ["b"], "x", "range", ["x"])).toEqual(openPath(["b", "x"]));
  });

  it("steps back when the selected entry is gone", () => {
    expect(trimSelection(openPath(["Users", "gone", "x"]), folders)).toEqual(openPath(["Users"]));
    const both = { path: ["Apps"], picked: ["gone", "Apps"], anchor: "Apps" };
    expect(trimSelection(both, folders).picked).toEqual(["Apps"]);
    const fine = openPath(["Users", "me"]);
    expect(trimSelection(fine, folders)).toBe(fine);
  });

  it("follows the arrow keys", () => {
    expect(move([], "ArrowDown")).toEqual(["Users"]);
    expect(move(["Users"], "ArrowDown")).toEqual(["Apps"]);
    expect(move(["Users"], "ArrowUp")).toEqual(["Users"]);
    expect(move(["note"], "ArrowDown")).toEqual(["note"]);
    expect(move(["Users"], "ArrowRight")).toEqual(["Users", "me"]);
    expect(move(["Users", "me"], "ArrowRight")).toEqual(["Users", "me"]);
    expect(move(["note"], "ArrowRight")).toEqual(["note"]);
    expect(move(["Users", "me"], "ArrowLeft")).toEqual(["Users"]);
    expect(move(["Apps"], "ArrowDown", "name")).toEqual(["note"]);
  });
});

it("formats sizes and ages", () => {
  expect([0, 999, 1500, 42_345_000_000, 494_000_000_000].map(bytes))
    .toEqual(["0 B", "999 B", "1.5 KB", "42.3 GB", "494 GB"]);
  const vi: T = (text) => text;
  expect([null, 0, 1, 45, 800].map((d) => age(d, vi)))
    .toEqual(["Không rõ", "Hôm nay", "1 ngày trước", "1 tháng trước", "2 năm trước"]);
});
