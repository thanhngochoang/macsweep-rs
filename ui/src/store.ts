import { useSyncExternalStore } from "react";
import { backend, call } from "./api";
import type { T } from "./format";
import { LENS_START, type AppSort, type Choices, type Filter, type ItemSort, type LensSort, type LensView } from "./logic";
import type { Analysis, Config, DeleteMode, Explanation, InstalledApp, LensEntry, ScanItem, Snapshot } from "./types";

export type Screen = "clean" | "lens" | "apps" | "ai" | "maintenance" | "history" | "settings";
export type SettingsTab = "general" | "ai" | "targets" | "safety";
export type Dialog =
  | { kind: "clean"; items: ScanItem[] }
  | { kind: "force"; item: ScanItem }
  | { kind: "uninstall"; app: InstalledApp }
  | { kind: "browsed"; folder: string[]; entries: LensEntry[]; mode: DeleteMode };
export interface Toast { id: number; message: string; is_error: boolean }

/** What the user asked the AI about in Space Lens. */
export interface LensQuestion { names: string[]; busy: boolean; answer?: Explanation; error?: string }

/** View state lives here too, so every screen is as the user left it when they come back. */
export interface AppState extends Snapshot {
  screen: Screen;
  settingsTab: SettingsTab;
  dialog: Dialog | null;
  toasts: Toast[];
  choices: Choices;
  itemId: string | null;
  filter: Filter;
  itemSort: ItemSort;
  itemSearch: string;
  folded: Record<string, boolean>;
  appId: string | null;
  appSort: AppSort;
  appSearch: string;
  /** Related files the user ticked or unticked, by path. */
  relatedChoices: Choices;
  lens: LensView;
  lensSort: LensSort;
  lensQuestion: LensQuestion | null;
}

const view = {
  screen: "clean",
  settingsTab: "general",
  dialog: null,
  toasts: [],
  choices: {},
  itemId: null,
  filter: "all",
  itemSort: "size",
  itemSearch: "",
  folded: {},
  appId: null,
  appSort: "size",
  appSearch: "",
  relatedChoices: {},
  lens: LENS_START,
  lensSort: "size",
  lensQuestion: null,
} satisfies Partial<AppState>;

let state: AppState | null = null;
const listeners = new Set<() => void>();

export function set(patch: Partial<AppState>) {
  if (!state) return;
  state = { ...state, ...patch };
  listeners.forEach((l) => l());
}

export const get = () => state as AppState;

export function useStore<R>(select: (s: AppState) => R): R {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => select(get()),
  );
}

const translate: Record<Config["language"], T> = { Vietnamese: (vi) => vi, English: (_, en) => en };
export const useT = (): T => translate[useStore((s) => s.config.language)];
export const getT = (): T => translate[get().config.language];

let nextToast = 0;
export function toast(message: string, is_error = false) {
  const id = nextToast++;
  set({ toasts: [...get().toasts, { id, message, is_error }] });
  setTimeout(() => dismissToast(id), is_error ? 9000 : 5000);
}
export const dismissToast = (id: number) => set({ toasts: get().toasts.filter((t) => t.id !== id) });

/** Runs a backend command and shows its error, if any. */
export function run(command: string, args?: Record<string, unknown>) {
  call(command, args).catch((e) => toast(String(e), true));
}

/** Settings apply and save as soon as they change. */
export function updateConfig(patch: Partial<Config>) {
  const config = { ...get().config, ...patch };
  set({ config });
  run("set_config", { config });
}

/**
 * Loads the current state. Events that arrive while the snapshot is on its way are newer than it,
 * so they win.
 */
export async function load() {
  const early: Partial<Snapshot> = {};
  const earlyAnalyses: Record<string, Analysis> = {};
  const parts = ["report", "history", "queue", "apps", "status"] as const;
  await Promise.all([
    ...parts.map((part) =>
      backend.on(part, (payload) => {
        if (state) set({ [part]: payload });
        else early[part] = payload;
      }),
    ),
    backend.on("analysis", (a: Analysis) => {
      if (state) set({ analyses: { ...state.analyses, [a.item_id]: a } });
      else earlyAnalyses[a.item_id] = a;
    }),
    backend.on("toast", (t: { message: string; is_error: boolean }) => toast(t.message, t.is_error)),
  ]);
  const snapshot = await call<Snapshot>("snapshot");
  state = { ...view, ...snapshot, ...early, analyses: { ...snapshot.analyses, ...earlyAnalyses } };
}
