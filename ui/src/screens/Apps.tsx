import { FolderOpen, RefreshCw, ShieldOff, Trash2 } from "lucide-react";
import { useEffect } from "react";
import { Button, Checkbox, Header, SearchField, Select, Tag } from "../components";
import { relatedChosen } from "../dialogs";
import { age, bytes } from "../format";
import { appSize, visibleApps } from "../logic";
import { get, run, set, useStore, useT } from "../store";
import type { InstalledApp } from "../types";

export function AppsScreen() {
  const t = useT();
  const { apps, appSearch, appSort, appId } = useStore((s) => s);
  const loading = useStore((s) => s.status.apps_loading);
  useEffect(() => {
    if (!get().apps.length) run("load_apps");
  }, []);
  const visible = visibleApps(apps, appSearch, appSort);
  const shown = visible.find((a) => a.id === appId) ?? visible[0];
  return (
    <>
      <Header title={t("Gỡ ứng dụng", "Uninstaller")}
        sub={t("Xóa ứng dụng cùng cache, dữ liệu và dịch vụ nền đi kèm", "Removes an app with its caches, data and background services")}>
        <Button icon={RefreshCw} busy={loading} onClick={() => run("load_apps")}>
          {loading ? t("Đang đọc", "Loading") : t("Tải lại", "Reload")}
        </Button>
      </Header>
      {!apps.length ? <div className="body skeletons"><i /><i /><i /><i /></div> : (
        <div className="body split">
          <div className="list-pane">
            <div className="toolbar">
              <SearchField value={appSearch} onChange={(v) => set({ appSearch: v })}
                placeholder={t(`Tìm trong ${apps.length} ứng dụng`, `Search ${apps.length} apps`)} />
              <Select label={t("Sắp xếp", "Sort")} value={appSort} onChange={(v) => set({ appSort: v })}
                options={[["size", t("Dung lượng", "Size")], ["oldest", t("Lâu chưa mở", "Least used")], ["name", t("Tên", "Name")]]} />
            </div>
            <div className="scroll">
              {!visible.length && <p className="hint">{t("Không có ứng dụng nào khớp.", "No matching apps.")}</p>}
              {visible.map((a) => <AppRow key={a.id} app={a} active={a === shown} />)}
            </div>
          </div>
          {shown && <AppDetail app={shown} />}
        </div>
      )}
    </>
  );
}

function AppRow({ app, active }: { app: InstalledApp; active: boolean }) {
  const t = useT();
  const queued = useStore((s) => s.queue.keys.includes(`app:${app.id}`));
  return (
    <div className={`item app ${active ? "active" : ""}`}>
      <button type="button" className="item-main" aria-current={active || undefined} onClick={() => set({ appId: app.id })}>
        <span className="tile" aria-hidden>{app.name.slice(0, 1).toUpperCase()}</span>
        <span className="item-text"><b>{app.name}</b><small>{age(app.last_used_days, t)}</small></span>
        {queued ? <Tag tone="info">{t("Trong hàng đợi", "Queued")}</Tag>
          : app.running_pids.length > 0 && <Tag tone="safe">{t("Đang chạy", "Running")}</Tag>}
        <span className="size">{bytes(appSize(app))}</span>
      </button>
    </div>
  );
}

function AppDetail({ app }: { app: InstalledApp }) {
  const t = useT();
  const choices = useStore((s) => s.relatedChoices);
  const queued = useStore((s) => s.queue.keys.includes(`app:${app.id}`));
  const setAll = (on: boolean) =>
    set({ relatedChoices: { ...choices, ...Object.fromEntries(app.related.map((r) => [r.path, on])) } });
  return (
    <aside className="inspector" aria-label={app.name}>
      <h2>{app.name}</h2>
      <p className="big">{bytes(appSize(app))}</p>
      <p className="path">{app.app_path}</p>
      <div className="actions">
        <Button variant="danger" icon={Trash2} disabled={app.is_self || queued}
          onClick={() => set({ dialog: { kind: "uninstall", app } })}>{t("Gỡ ứng dụng", "Uninstall")}</Button>
        <Button icon={FolderOpen} onClick={() => run("reveal", { path: app.app_path })}>{t("Hiện trong Finder", "Show in Finder")}</Button>
        {app.bundle_id && !queued && (
          <Button variant="ghost" icon={ShieldOff} onClick={() => run("reset_app_permissions", { appId: app.id })}>
            {t("Chỉ xóa quyền", "Reset permissions only")}
          </Button>
        )}
      </div>
      {app.is_self && <p>{t("Đây là chính MacSweep nên không tự gỡ được.", "This is MacSweep itself, so it cannot remove itself.")}</p>}
      <dl>
        <dt>{t("Phiên bản", "Version")}</dt><dd>{app.version || t("Không rõ", "Unknown")}</dd>
        <dt>{t("Mã ứng dụng", "Bundle ID")}</dt><dd>{app.bundle_id || t("Không có", "None")}</dd>
        <dt>{t("Mở lần cuối", "Last opened")}</dt><dd>{age(app.last_used_days, t)}</dd>
        <dt>{t("Riêng ứng dụng", "App only")}</dt><dd>{bytes(app.app_size_bytes)}</dd>
      </dl>
      <section>
        <div className="section-head">
          <h3>{t(`Dữ liệu đi kèm (${app.related.length})`, `Related data (${app.related.length})`)}</h3>
          {app.related.length > 1 && <>
            <Button variant="ghost" onClick={() => setAll(true)}>{t("Chọn hết", "All")}</Button>
            <Button variant="ghost" onClick={() => setAll(false)}>{t("Bỏ hết", "None")}</Button>
          </>}
        </div>
        {!app.related.length && <p>{t("Không tìm thấy dữ liệu nào ngoài ứng dụng.", "Nothing found outside the app.")}</p>}
        {app.related.map((r) => (
          <div className="related" key={r.path}>
            <Checkbox label={r.path} checked={relatedChosen(r, choices)}
              onChange={(on) => set({ relatedChoices: { ...choices, [r.path]: on } })} />
            <span className="item-text"><b>{r.kind}</b><small title={r.path}>{r.path}</small></span>
            <span className="size">{bytes(r.size_bytes)}</span>
          </div>
        ))}
      </section>
    </aside>
  );
}
