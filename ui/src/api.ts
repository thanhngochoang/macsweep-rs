import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface Backend {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  on(event: string, handler: (payload: never) => void): Promise<unknown>;
}

const tauri: Backend = {
  call: (command, args) => invoke(command, args),
  on: (event, handler) => listen(event, (e) => handler(e.payload as never)),
};

/** The app itself, or sample data when the page runs in a plain browser (`npm run dev`). */
export const backend: Backend =
  import.meta.env.DEV && !isTauri() ? (await import("./mock")).mockBackend : tauri;

export const call = backend.call;
