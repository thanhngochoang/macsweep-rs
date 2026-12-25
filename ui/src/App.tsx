import { CircleArrowUp, Clock, FolderSearch, HardDrive, LayoutDashboard, ListX, PackageX, Settings, Sparkles, TriangleAlert, Wrench, X,
  CircleCheck, type LucideIcon,
} from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { Button, IconButton, Spinner } from "./components";
import { Dialogs } from "./dialogs";
import { bytes } from "./format";
import { AiScreen } from "./screens/Ai";
import { AppsScreen } from "./screens/Apps";
import { CleanScreen } from "./screens/Clean";
import { HistoryScreen } from "./screens/History";
import { LensScreen } from "./screens/Lens";
import { MaintenanceScreen } from "./screens/Maintenance";
import { SettingsScreen } from "./screens/Settings";
import { dismissToast, run, set, useStore, useT, type Screen } from "./store";

const SCREENS: Record<Screen, () => ReactNode> = {
  clean: CleanScreen,
  lens: LensScreen,
  apps: AppsScreen,
  ai: AiScreen,
  maintenance: MaintenanceScreen,
  history: HistoryScreen,
  settings: SettingsScreen,
};

export function App() {
  const screen = useStore((s) => s.screen);
  const theme = useStore((s) => s.config.theme);
  const language = useStore((s) => s.config.language);
  useEffect(() => {
    document.documentElement.dataset.theme = theme.toLowerCase();
    document.documentElement.lang = language === "Vietnamese" ? "vi" : "en";
  }, [theme, language]);
  const Current = SCREENS[screen];
  return (
    <>
      <Sidebar />
      <main>
        <Current />
        <QueueBar />
      </main>
      <Dialogs />
      <Toasts />
    </>
  );
}

function Sidebar() {
  const t = useT();
  const screen = useStore((s) => s.screen);
  const link = (id: Screen, icon: LucideIcon, text: string) => {
    const Icon = icon;
    return (
      <button type="button" className="nav" aria-current={screen === id ? "page" : undefined}
        onClick={() => set({ screen: id })}>
        <Icon size={17} aria-hidden />{text}
      </button>
    );
  };
  return (
    <nav className="sidebar" aria-label={t("Màn hình", "Screens")}>
      <div className="drag" data-tauri-drag-region />
      {link("clean", LayoutDashboard, t("Nặng & cũ", "Large & Old"))}
      {link("lens", FolderSearch, t("Thư mục", "Folder Lens"))}
      {link("apps", PackageX, t("Gỡ ứng dụng", "Uninstaller"))}
      <hr />
      {link("ai", Sparkles, t("Phân loại AI", "AI classifier"))}
      {link("maintenance", Wrench, t("Bảo trì macOS", "Maintenance"))}
      {link("history", Clock, t("Lịch sử", "History"))}
      <div className="grow" data-tauri-drag-region />
      <DiskMeter />
      {link("settings", Settings, t("Cài đặt", "Settings"))}
      <Version />
    </nav>
  );
}

function Version() {
  const t = useT();
  const { version, update } = useStore((s) => s.status);
  if (!update) return <p className="version">{t("Phiên bản", "Version")} {version}</p>;
  return (
    <button type="button" className="version update" onClick={() => run("open_release_page")}
      title={t("Mở trang tải về trên GitHub", "Opens the download page on GitHub")}>
      <CircleArrowUp size={15} aria-hidden />{t(`Có bản mới ${update}`, `Version ${update} is out`)}
    </button>
  );
}

function DiskMeter() {
  const t = useT();
  const disk = useStore((s) => s.report?.disk ?? s.disk);
  const last = useStore((s) => s.history[0]?.timestamp);
  const every = useStore((s) => s.config.reminder_interval_days);
  const days = last ? Math.floor((Date.now() - Date.parse(last)) / 86_400_000) : null;
  return (
    <div className="disk-meter">
      <div className="row"><HardDrive size={15} aria-hidden /><b>{bytes(disk.available_bytes)}</b> {t("còn trống", "free")}</div>
      <div className="meter"><i style={{ width: `${(disk.used_bytes / disk.total_bytes) * 100}%` }} /></div>
      {days !== null && (
        <p className={days >= every ? "warn-text" : undefined}>
          {days === 0
            ? t("Đã dọn hôm nay", "Cleaned today")
            : t(`Dọn gần nhất: ${days} ngày trước`, `Last cleaned ${days} days ago`)}
        </p>
      )}
    </div>
  );
}

function QueueBar() {
  const t = useT();
  const { running, pending } = useStore((s) => s.queue);
  const [open, setOpen] = useState(false);
  if (!running) return null;
  return (
    <section className="queue" aria-label={t("Hàng đợi", "Queue")}>
      {open && pending.length > 0 && (
        <ul>
          {pending.map((p) => (
            <li key={p.id}>
              <span>{p.title}</span>
              <IconButton icon={X} label={t("Bỏ khỏi hàng đợi", "Remove from queue")}
                onClick={() => run("cancel_task", { id: p.id })} />
            </li>
          ))}
        </ul>
      )}
      <div className="queue-now">
        <Spinner />
        <div className="grow" aria-live="polite">
          <b>{running.stopping ? t("Đang dừng sau mục này", "Stopping after this item") : running.title}</b>
          <p>{running.current ?? ""}{running.total > 1 && ` (${Math.min(running.done + 1, running.total)}/${running.total})`}</p>
        </div>
        {pending.length > 0 && (
          <Button variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>
            {t(`${pending.length} việc chờ`, `${pending.length} waiting`)}
          </Button>
        )}
        <Button icon={ListX} disabled={running.stopping} onClick={() => run("stop_queue")}>
          {t("Dừng hết", "Stop all")}
        </Button>
      </div>
      <div className="meter"><i style={{ width: `${(running.done / Math.max(running.total, 1)) * 100}%` }} /></div>
    </section>
  );
}

function Toasts() {
  const t = useT();
  const toasts = useStore((s) => s.toasts);
  return (
    <div className="toasts" role="status">
      {toasts.map((x) => (
        <div key={x.id} className={`toast ${x.is_error ? "error" : ""}`}>
          {x.is_error ? <TriangleAlert size={17} aria-hidden /> : <CircleCheck size={17} aria-hidden />}
          <span>{x.message}</span>
          <IconButton icon={X} label={t("Đóng", "Dismiss")} onClick={() => dismissToast(x.id)} />
        </div>
      ))}
    </div>
  );
}
