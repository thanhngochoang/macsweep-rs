import { ShieldAlert, TriangleAlert } from "lucide-react";
import { useEffect, useState } from "react";
import { call } from "./api";
import { Button, CheckRow, Modal } from "./components";
import { bytes } from "./format";
import { isInUse, sum } from "./logic";
import { get, run, set, toast, useStore, useT } from "./store";
import type { BlockedEntry, DeleteMode, InstalledApp, LensEntry, Related, ScanItem } from "./types";

const close = () => set({ dialog: null });

export const relatedChosen = (r: Related, choices: Record<string, boolean>) => choices[r.path] ?? r.selected;

export function cleanItems(items: ScanItem[]) {
  run("clean", { ids: items.map((i) => i.id), deleteMode: get().config.delete_mode });
}

export function Dialogs() {
  const dialog = useStore((s) => s.dialog);
  if (dialog?.kind === "clean") return <CleanDialog items={dialog.items} />;
  if (dialog?.kind === "force") return <ForceDialog item={dialog.item} />;
  if (dialog?.kind === "uninstall") return <UninstallDialog app={dialog.app} />;
  if (dialog?.kind === "browsed") return <BrowsedDialog {...dialog} />;
  return null;
}

function BrowsedDialog({ folder, entries, mode }: { folder: string[]; entries: LensEntry[]; mode: DeleteMode }) {
  const t = useT();
  const [blocked, setBlocked] = useState<BlockedEntry[] | null>(null);
  useEffect(() => {
    call<BlockedEntry[]>("lens_check_delete", { folder, names: entries.map((e) => e.name), deleteMode: mode })
      .then(setBlocked, (e) => { close(); toast(String(e), true); });
  }, []);
  if (!blocked) return null;
  const allowed = entries.filter((e) => !blocked.some((b) => b.name === e.name));
  const what = allowed.length === 1 ? `"${allowed[0].name}"` : t(`${allowed.length} mục`, `${allowed.length} items`);
  const toTrash = mode === "MoveToTrash";
  const title = !allowed.length ? t("Không xóa được", "This cannot be deleted")
    : toTrash ? t(`Đưa ${what} vào Thùng rác?`, `Move ${what} to the Trash?`)
    : t(`Xóa vĩnh viễn ${what}?`, `Permanently delete ${what}?`);
  return (
    <Modal title={title} onClose={close}
      actions={<>
        <Button onClick={close}>{allowed.length ? t("Hủy", "Cancel") : t("Đóng", "Close")}</Button>
        {allowed.length > 0 && (
          <Button variant={toTrash ? "primary" : "danger"} onClick={() => {
            run("lens_delete", { folder, names: allowed.map((e) => e.name), deleteMode: mode });
            close();
          }}>{toTrash ? t("Đưa vào Thùng rác", "Move to Trash") : t("Xóa vĩnh viễn", "Delete permanently")}</Button>
        )}
      </>}>
      <p className="path">/{folder.join("/")}</p>
      {allowed.length > 0 && <>
        <p>{toTrash
          ? t("Bạn lấy lại được từ Thùng rác. Dung lượng chỉ trống khi bạn đổ Thùng rác.", "You can get it back from the Trash. Space is freed once you empty the Trash.")
          : t("Không lấy lại được.", "This cannot be undone.")}</p>
        <ul className="lines">
          {allowed.map((e) => <li key={e.name}><span>{e.name}</span><b>{bytes(e.size_bytes)}</b></li>)}
        </ul>
        {allowed.length > 1 && <p>{t("Tổng cộng", "Total")} <b>{bytes(sum(allowed, (e) => e.size_bytes))}</b></p>}
      </>}
      {blocked.length > 0 && (
        <div className="callout warn"><ShieldAlert size={17} aria-hidden />
          <div><b>{t("Được bảo vệ, sẽ không xóa", "Protected, will not be deleted")}</b>
            <ul>{blocked.map((b) => <li key={b.name}>{b.name}: {b.reason}</li>)}</ul></div>
        </div>
      )}
    </Modal>
  );
}

function CleanDialog({ items }: { items: ScanItem[] }) {
  const t = useT();
  const toTrash = useStore((s) => s.config.delete_mode) === "MoveToTrash";
  const size = bytes(sum(items, (i) => i.size_bytes));
  return (
    <Modal title={t(`Dọn ${items.length} mục, ${size}?`, `Clean ${items.length} items, ${size}?`)} onClose={close}
      actions={<>
        <Button onClick={close}>{t("Hủy", "Cancel")}</Button>
        <Button variant={toTrash ? "primary" : "danger"} onClick={() => { cleanItems(items); close(); }}>
          {toTrash ? t("Dọn", "Clean") : t("Xóa vĩnh viễn", "Delete permanently")}
        </Button>
      </>}>
      <p>
        {toTrash
          ? t("Thư mục và file sẽ vào Thùng rác, bạn có thể lấy lại. Riêng Thùng rác, Docker, Homebrew và snapshot thì xóa hẳn.",
              "Files and folders go to the Trash, where you can get them back. Trash contents, Docker, Homebrew and snapshots are deleted for good.")
          : t("Các mục này bị xóa vĩnh viễn, không lấy lại được.", "These items are deleted permanently and cannot be recovered.")}
      </p>
      <ul className="lines">
        {items.map((i) => <li key={i.id}><span>{i.name}</span><b>{bytes(i.size_bytes)}</b></li>)}
      </ul>
    </Modal>
  );
}

function ForceDialog({ item }: { item: ScanItem }) {
  const t = useT();
  const busy = isInUse(item);
  const [kill, setKill] = useState(busy);
  const [ack, setAck] = useState(false);
  return (
    <Modal title={t(`Buộc xóa "${item.name}"?`, `Force delete "${item.name}"?`)} onClose={close}
      actions={<>
        <Button onClick={close}>{t("Hủy", "Cancel")}</Button>
        <Button variant="danger" disabled={!ack}
          onClick={() => { run("force_clean", { id: item.id, killProcesses: kill }); close(); }}>
          {t("Xóa vĩnh viễn", "Delete permanently")} {bytes(item.size_bytes)}
        </Button>
      </>}>
      <p className="path">{item.display_path}</p>
      {item.requires_admin && (
        <p>{t("macOS sẽ hỏi mật khẩu quản trị hoặc Touch ID.", "macOS will ask for an administrator password or Touch ID.")}</p>
      )}
      {busy && (
        <div className="callout warn">
          <TriangleAlert size={17} aria-hidden />
          <div>
            <b>{t("Đang có tiến trình dùng mục này", "Running processes are using this item")}</b>
            <ul>{item.active_processes.map((p) => <li key={p.pid}>{p.name} (PID {p.pid})</li>)}</ul>
            <CheckRow checked={kill} onChange={setKill}>
              {t("Tắt các tiến trình này trước khi xóa", "Quit these processes first")}
            </CheckRow>
          </div>
        </div>
      )}
      <CheckRow checked={ack} onChange={setAck}>
        {t("Tôi hiểu mục này bị xóa vĩnh viễn, không qua Thùng rác", "I understand this is permanent and skips the Trash")}
      </CheckRow>
    </Modal>
  );
}

function UninstallDialog({ app }: { app: InstalledApp }) {
  const t = useT();
  const choices = useStore((s) => s.relatedChoices);
  const deleteMode = useStore((s) => s.config.delete_mode);
  const related = app.related.filter((r) => relatedChosen(r, choices));
  const [reset, setReset] = useState(true);
  const [unload, setUnload] = useState(true);
  const [ack, setAck] = useState(false);
  const uninstall = () => {
    run("uninstall", {
      appId: app.id, related: related.map((r) => r.path), resetPermissions: reset, unloadLaunchItems: unload, deleteMode,
    });
    close();
  };
  return (
    <Modal title={t(`Gỡ ${app.name}?`, `Uninstall ${app.name}?`)} onClose={close}
      actions={<>
        <Button onClick={close}>{t("Hủy", "Cancel")}</Button>
        <Button variant="danger" disabled={!ack} onClick={uninstall}>{t("Gỡ ứng dụng", "Uninstall")}</Button>
      </>}>
      <p>
        {t(`Xóa ứng dụng và ${related.length} mục dữ liệu đi kèm đã chọn, tổng `,
           `Removes the app and the ${related.length} related items you selected, `)}
        <b>{bytes(app.app_size_bytes + sum(related, (r) => r.size_bytes))}</b>
        {deleteMode === "MoveToTrash"
          ? t(". Tất cả vào Thùng rác.", " in total. Everything goes to the Trash.")
          : t(". Xóa vĩnh viễn, không lấy lại được.", " in total. This is permanent.")}
      </p>
      {app.running_pids.length > 0 && (
        <div className="callout warn"><TriangleAlert size={17} aria-hidden />
          {t("Ứng dụng đang chạy và sẽ bị tắt.", "The app is running and will be quit.")}
        </div>
      )}
      <CheckRow checked={reset} onChange={setReset}>
        {t("Xóa các quyền đã cấp (camera, micro, file...)", "Reset its permissions (camera, microphone, files...)")}
      </CheckRow>
      <CheckRow checked={unload} onChange={setUnload}>
        {t("Tắt và gỡ các dịch vụ chạy nền của ứng dụng", "Stop and unload its background services")}
      </CheckRow>
      <CheckRow checked={ack} onChange={setAck}>
        {t(`Tôi muốn gỡ ${app.name} và dữ liệu đã chọn`, `I want to remove ${app.name} and the selected data`)}
      </CheckRow>
    </Modal>
  );
}
