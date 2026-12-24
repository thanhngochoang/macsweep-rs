import { CircleCheck, Play, RefreshCw, ShieldAlert, ShieldCheck, TriangleAlert } from "lucide-react";
import { Button, Header, Tag } from "../components";
import { run, useStore, useT } from "../store";
import type { MaintenanceTask } from "../types";

export function MaintenanceScreen() {
  const t = useT();
  const status = useStore((s) => s.status);
  const snapshots = status.apfs_snapshots;
  const tasks: [MaintenanceTask, string, string, boolean][] = [
    ["ThinApfsSnapshots", t("Xả snapshot APFS", "Thin APFS snapshots"),
      snapshots.length
        ? t(`macOS đang giữ ${snapshots.length} bản chụp cục bộ. Xả để lấy lại dung lượng.`, `macOS keeps ${snapshots.length} local snapshots. Thin them to get space back.`)
        : t("Hiện không có snapshot nào. Vẫn có thể yêu cầu macOS giải phóng vùng tạm.", "There are none right now. macOS can still free its purgeable space."), false],
    ["ResetQuickLookCache", t("Xóa cache xem trước", "Clear Quick Look cache"),
      t("Ảnh xem trước file của Finder. macOS tự tạo lại khi cần.", "Finder's file previews. macOS makes them again when needed."), false],
    ["FlushFontCache", t("Làm mới cache font", "Refresh font cache"),
      t("Dùng khi chữ hiển thị sai hoặc cache font phình to.", "For broken text rendering or an oversized font cache."), false],
    ["PruneUnavailableSimulators", t("Xóa simulator Xcode lỗi thời", "Remove outdated Xcode simulators"),
      t("Các simulator iOS, watchOS mà Xcode hiện tại không dùng được nữa.", "iOS and watchOS simulators the current Xcode can no longer use."), false],
    ["FlushDnsCache", t("Xóa cache DNS", "Flush DNS cache"),
      t("Dùng khi trang web đã đổi địa chỉ mà máy vẫn vào địa chỉ cũ.", "For sites that moved while this Mac still opens the old address."), true],
    ["RebuildSpotlightIndex", t("Tạo lại chỉ mục Spotlight", "Rebuild Spotlight index"),
      t("Dùng khi tìm kiếm bị thiếu hoặc chỉ mục quá lớn. Tìm kiếm sẽ chậm cho tới khi tạo xong.", "For missing search results or a huge index. Search is slow until it finishes."), true],
  ];
  return (
    <>
      <Header title={t("Bảo trì macOS", "Maintenance")} sub={t("Các công cụ có sẵn của macOS", "Tools built into macOS")}>
        <Button icon={RefreshCw} onClick={() => run("refresh_os_status")}>{t("Kiểm tra lại", "Check again")}</Button>
      </Header>
      <div className="body scroll page">
        <section className={`callout ${status.full_disk_access ? "safe" : "warn"}`}>
          {status.full_disk_access ? <ShieldCheck size={20} aria-hidden /> : <ShieldAlert size={20} aria-hidden />}
          <div className="grow">
            <b>{status.full_disk_access ? t("Đã có quyền truy cập toàn bộ ổ đĩa", "Full Disk Access is on") : t("Chưa có quyền truy cập toàn bộ ổ đĩa", "Full Disk Access is off")}</b>
            <p>{status.full_disk_access
              ? t("MacSweep đọc được Thùng rác, file cài đặt cũ và dữ liệu của mọi ứng dụng.", "MacSweep can read the Trash, old installers and every app's data.")
              : t("Bật MacSweep AI trong Cài đặt hệ thống rồi mở lại app để quét cả Thùng rác, file cài đặt cũ và dữ liệu ứng dụng.", "Turn on MacSweep AI in System Settings, then reopen the app to include the Trash, old installers and app data.")}</p>
          </div>
          {!status.full_disk_access && <Button onClick={() => run("open_access_settings")}>{t("Mở Cài đặt", "Open Settings")}</Button>}
        </section>
        {status.maintenance_output && (
          <section className={`callout ${status.maintenance_output.success ? "safe" : "danger"}`} role="status">
            {status.maintenance_output.success ? <CircleCheck size={18} aria-hidden /> : <TriangleAlert size={18} aria-hidden />}
            <span className="prewrap">{status.maintenance_output.message}</span>
          </section>
        )}
        <section className="card rows">
          {tasks.map(([task, title, text, admin]) => (
            <div className="setting" key={task}>
              <div><b>{title}</b> {admin && <Tag tone="muted">{t("Cần admin", "Needs admin")}</Tag>}<p>{text}</p></div>
              <Button icon={Play} aria-label={`${t("Chạy", "Run")}: ${title}`} busy={status.maintenance_busy === task}
                disabled={status.maintenance_busy !== null} onClick={() => run("run_maintenance", { task })}>
                {t("Chạy", "Run")}
              </Button>
            </div>
          ))}
        </section>
      </div>
    </>
  );
}
