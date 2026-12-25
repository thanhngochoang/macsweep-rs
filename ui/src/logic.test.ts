import { describe, expect, it } from "vitest";
import { age, bytes, share, type T } from "./format";
import {
  canClean, copiedPaths, extend, goBack, goForward, isSelected, keepExisting, LENS_START, openFolder, packBubbles, selectSafe,
  step, SWIPE_START, targets, toggle, trackSwipe, visibleItems, type LensView,
} from "./logic";
import type { ScanItem } from "./types";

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

describe("Space Lens", () => {
  it("copies full paths, one per line", () => {
    expect(copiedPaths(["Users", "me"], ["Ảnh cũ", "a.txt"])).toBe("/Users/me/Ảnh cũ\n/Users/me/a.txt");
    expect(copiedPaths([], ["Users"])).toBe("/Users");
    expect(copiedPaths([], [])).toBe("/");
  });

  const at = (folder: string[], over: Partial<LensView> = {}): LensView => ({ ...LENS_START, folder, ...over });

  it("goes back and forward like a browser", () => {
    const me = openFolder(openFolder(LENS_START, ["Users"]), ["Users", "me"]);
    const back = goBack(me);
    // The cursor is on the folder just left, so the way back in is one key away.
    expect(back).toMatchObject({ folder: ["Users"], cursor: "me", picked: [], forward: [["Users", "me"]] });
    expect(goForward(back)).toMatchObject({ folder: ["Users", "me"], back: [[], ["Users"]], forward: [] });
    expect(goBack(LENS_START)).toBe(LENS_START);
    expect(goForward(me)).toBe(me);
    expect(openFolder(back, ["Apps"]).forward).toEqual([]);
    expect(openFolder(me, ["Users", "me"])).toBe(me);
  });

  it("ticks single entries and ranges, and acts on the cursor when nothing is ticked", () => {
    const shown = ["a", "b", "c", "d"];
    const b = toggle(at([]), "b");
    expect(b).toMatchObject({ picked: ["b"], cursor: "b" });
    expect(toggle(b, "b").picked).toEqual([]);
    expect(extend(b, "d", shown)).toMatchObject({ picked: ["b", "c", "d"], cursor: "d" });
    expect(extend(at([]), "c", shown).picked).toEqual(["c"]);
    expect(targets(b)).toEqual(["b"]);
    expect(targets(at([], { cursor: "c" }))).toEqual(["c"]);
    expect(targets(at([]))).toEqual([]);
  });

  it("forgets ticked entries that are gone", () => {
    const view = at([], { picked: ["a", "gone"], cursor: "gone" });
    expect(keepExisting(view, ["a", "b"])).toMatchObject({ picked: ["a"], cursor: null });
    const fine = at([], { picked: ["a"], cursor: "b" });
    expect(keepExisting(fine, ["a", "b"])).toBe(fine);
  });

  it("moves the cursor and stops at both ends", () => {
    const shown = ["a", "b"];
    expect([[null, 1], ["a", 1], ["b", 1], ["a", -1]].map(([c, d]) => step(c as string | null, d as number, shown))).toEqual(["a", "b", "b", "a"]);
    expect(step(null, 1, [])).toBe(null);
  });

  it("turns one trackpad swipe into one step, including its momentum", () => {
    const go = (events: [number, number, number][]) => {
      let swipe = SWIPE_START;
      return events.map(([dx, dy, time]) => (swipe = trackSwipe(swipe, dx, dy, time)).go).filter(Boolean);
    };
    expect(go([[-60, 0, 0], [-60, 2, 16], [-60, 0, 32], [-40, 0, 48], [-200, 0, 64]])).toEqual(["back"]);
    expect(go([[80, 0, 0], [80, 0, 16]])).toEqual(["forward"]);
    expect(go([[-150, 0, 0], [-150, 0, 1000]])).toEqual(["back", "back"]);
    expect(go([[-90, 300, 0], [-90, 300, 16]])).toEqual([]);
  });
});

describe("bubbles", () => {
  const entry = (id: string, size_bytes: number) => ({ id, size_bytes });

  it("draws areas in proportion to sizes, without overlap and inside the box", () => {
    const list = Array.from({ length: 20 }, (_, i) => entry(`f${i}`, 1000 / (i + 1)));
    const { bubbles } = packBubbles(list, 600, 400);
    expect(bubbles).toHaveLength(20);
    expect((bubbles[0].r / bubbles[3].r) ** 2).toBeCloseTo(4);
    for (const a of bubbles) {
      expect(Math.min(a.x - a.r, a.y - a.r, 600 - a.x - a.r, 400 - a.y - a.r)).toBeGreaterThan(-0.01);
      for (const b of bubbles) if (a !== b) expect(Math.hypot(a.x - b.x, a.y - b.y)).toBeGreaterThan(a.r + b.r);
    }
  });

  it("joins what is too small to see into one bubble", () => {
    const { bubbles, rest } = packBubbles([entry("x", 10), entry("big", 1e9), entry("y", 5), entry("z", 0)], 300, 300);
    expect(bubbles.map((b) => b.id)).toEqual(["big", null]);
    expect(rest).toEqual({ count: 3, size_bytes: 15 });
  });

  it("draws nothing for an empty folder", () => {
    expect(packBubbles([], 300, 300).bubbles).toEqual([]);
    expect(packBubbles([entry("a", 0)], 300, 300).bubbles).toEqual([]);
    expect(packBubbles([entry("a", 9)], 0, 0).bubbles).toEqual([]);
  });
});

it("formats sizes and ages", () => {
  expect([0, 999, 1500, 42_345_000_000, 494_000_000_000].map(bytes))
    .toEqual(["0 B", "999 B", "1.5 KB", "42.3 GB", "494 GB"]);
  expect([[0, 9], [1, 9999], [5, 100], [1, 3], [9, 9], [1, 0]].map(([a, b]) => share(a, b))).toEqual(["0%", "< 0.1%", "5.0%", "33%", "100%", "0%"]);
  const vi: T = (text) => text;
  expect([null, 0, 1, 45, 800].map((d) => age(d, vi)))
    .toEqual(["Không rõ", "Hôm nay", "1 ngày trước", "1 tháng trước", "2 năm trước"]);
});
