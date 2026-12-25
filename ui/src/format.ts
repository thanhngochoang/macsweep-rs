import type { Category, Safety, Verdict } from "./types";

/** Picks the text for the current language. */
export type T = (vi: string, en: string) => string;

/** Same output as `format_bytes` in src/format.rs. */
export function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1000 && i < units.length - 1) {
    n /= 1000;
    i++;
  }
  return `${i === 0 ? n : n.toFixed(n >= 100 ? 0 : 1)} ${units[i]}`;
}

/** `part` of `whole` in percent. */
export function share(part: number, whole: number): string {
  const percent = whole > 0 ? (part / whole) * 100 : 0;
  return percent > 0 && percent < 0.1 ? "< 0.1%" : `${percent.toFixed(percent >= 10 || percent === 0 ? 0 : 1)}%`;
}

export function age(days: number | null, t: T): string {
  if (days === null) return t("Không rõ", "Unknown");
  if (days === 0) return t("Hôm nay", "Today");
  if (days < 30) return t(`${days} ngày trước`, days === 1 ? "1 day ago" : `${days} days ago`);
  if (days < 365) return t(`${Math.floor(days / 30)} tháng trước`, `${Math.floor(days / 30)} mo ago`);
  return t(`${Math.floor(days / 365)} năm trước`, `${Math.floor(days / 365)} yr ago`);
}

/** Time for today, date and time otherwise. */
export function dateTime(ms: number): string {
  const d = new Date(ms);
  const time = d.toLocaleTimeString("vi-VN", { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString() ? time : `${time}, ${d.toLocaleDateString("vi-VN")}`;
}

export const count = (n: number) => n.toLocaleString("en-US");

export function categoryLabel(c: Category, t: T): string {
  const labels: Record<Category, [string, string]> = {
    DevCache: ["Cache lập trình", "Dev cache"],
    Docker: ["Docker", "Docker"],
    VirtualMachine: ["Máy ảo & Emulator", "VMs & emulators"],
    IdeAndEditor: ["IDE & Editor", "IDEs & editors"],
    AiModels: ["Model AI cục bộ", "Local AI models"],
    BrowserAndApp: ["Trình duyệt & App", "Browsers & apps"],
    ProjectBuild: ["Build dự án", "Project build"],
    SystemLeftover: ["Tồn dư hệ thống", "System leftovers"],
    Custom: ["Thư mục tùy chỉnh", "Custom"],
  };
  return t(...labels[c]);
}

export const safetyLabel = (s: Safety, t: T) =>
  ({ Safe: t("An toàn", "Safe"), Review: t("Cân nhắc", "Review"), Caution: t("Thận trọng", "Caution") })[s];

export const verdictLabel = (v: Verdict, t: T) =>
  ({
    JunkSafeDelete: t("Rác, nên xóa", "Junk, safe to delete"),
    ReviewNeeded: t("Kiểm tra trước khi xóa", "Check before deleting"),
    KeepInUse: t("Nên giữ lại", "Better keep it"),
  })[v];

export type Tone = "safe" | "warn" | "danger" | "info" | "muted";
export const safetyTone = (s: Safety): Tone => ({ Safe: "safe", Review: "warn", Caution: "danger" } as const)[s];
export const verdictTone = (v: Verdict): Tone =>
  ({ JunkSafeDelete: "safe", ReviewNeeded: "warn", KeepInUse: "info" } as const)[v];
