import { useVirtualizer } from "@tanstack/react-virtual";
import { ChevronRight, File, Folder, FolderOpen, FolderSearch, RefreshCw, Settings, Sparkles, Trash2, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { call } from "../api";
import { Button, Empty, Header, IconButton, Segmented, Spinner } from "../components";
import { bytes, count, dateTime } from "../format";
import {
  copiedPaths, lensColumns, lensKey, moveLens, openPath, pick, shownNames, sortEntries, sum, trimSelection, type LensFolders,
} from "../logic";
import { get, run, set, toast, useStore, useT, type LensQuestion } from "../store";
import type { DeleteMode, Explanation, LensFolder, LensProgress } from "../types";

export function LensScreen() {
  const t = useT();
  const scanning = useStore((s) => s.status.lens_scanning);
  const updating = useStore((s) => s.status.lens_updating);
  const measured = useStore((s) => s.status.lens_version > 0);
  const measuredAt = useStore((s) => s.status.lens_measured_at);
  const sort = useStore((s) => s.lensSort);
  return (
    <>
      <Header title={t("Thư mục", "Folder Lens")}
        sub={measuredAt
          ? t(`Đo lúc ${dateTime(measuredAt)}`, `Measured ${dateTime(measuredAt)}`)
          : t("Dung lượng của mọi thư mục và file trên ổ cứng", "The size of every folder and file on the disk")}>
        {measured && <>
          <Segmented label={t("Sắp xếp", "Sort")} value={sort} onChange={(v) => set({ lensSort: v })}
            options={[["size", t("Dung lượng", "Size")], ["name", t("Tên", "Name")]]} />
          {!scanning && <Button onClick={() => run("lens_scan", { fromScratch: true })}
            title={t("Đọc lại cả ổ cứng. Chỉ cần khi số liệu có vẻ sai.", "Reads the whole disk again. Only needed if the sizes look wrong.")}>
            {t("Đo từ đầu", "Start over")}</Button>}
          <Button icon={RefreshCw} busy={scanning} onClick={() => run("lens_scan", { fromScratch: false })}
            title={t("Chỉ đọc lại những thư mục đã thay đổi", "Reads only the folders that changed")}>
            {scanning ? t("Đang cập nhật", "Updating") : t("Cập nhật", "Update")}
          </Button>
        </>}
      </Header>
      {scanning && (updating ? <Updating /> : <Progress />)}
      {measured ? <Browser /> : !scanning && <Start />}
    </>
  );
}

function Start() {
  const t = useT();
  const disk = useStore((s) => s.report?.disk ?? s.disk);
  return (
    <Empty icon={FolderSearch} title={t("Đi vào từng thư mục, thấy ngay dung lượng", "Step into any folder and see its size")}>
      <p>{t(`Cần đo ${bytes(disk.used_bytes)} dữ liệu một lần, có thể mất vài phút. Chỉ đọc, không xóa gì. macOS có thể hỏi quyền truy cập vài thư mục.`,
            `This measures ${bytes(disk.used_bytes)} of data once and can take a few minutes. It only reads. macOS may ask for access to some folders.`)}</p>
      <Button variant="primary" onClick={() => run("lens_scan", { fromScratch: true })}>{t("Đo ổ cứng", "Measure the disk")}</Button>
    </Empty>
  );
}

function Updating() {
  const t = useT();
  return (
    <section className="lens-progress">
      <div className="row">
        <Spinner />
        <span className="grow" aria-live="polite">{t("Đang đọc lại những thư mục đã thay đổi", "Reading the folders that changed")}</span>
        <Button icon={X} onClick={() => run("lens_cancel")}>{t("Hủy", "Cancel")}</Button>
      </div>
    </section>
  );
}

function Progress() {
  const t = useT();
  const [progress, setProgress] = useState<LensProgress | null>(null);
  useEffect(() => {
    const read = () => call<LensProgress | null>("lens_progress").then((p) => p && setProgress(p));
    read();
    const timer = setInterval(read, 500);
    return () => clearInterval(timer);
  }, []);
  return (
    <section className="lens-progress">
      <div className="row">
        <Spinner />
        <span className="grow" aria-live="polite">
          {t("Đã đọc", "Read")} <b>{bytes(progress?.read_bytes ?? 0)}</b> {t("trên", "of")} {bytes(progress?.used_bytes ?? 0)}
        </span>
        <Button icon={X} onClick={() => run("lens_cancel")}>{t("Hủy", "Cancel")}</Button>
      </div>
      <div className="meter"><i style={{ width: `${(progress?.fraction ?? 0) * 100}%` }} /></div>
    </section>
  );
}

async function askAi(names: string[]) {
  const question: LensQuestion = { names, busy: get().config.ai.backend !== "OnDeviceMl" };
  set({ lensQuestion: question });
  if (!question.busy) return;
  const result = await call<Explanation>("lens_explain", { names }).then((answer) => ({ answer }), (e) => ({ error: String(e) }));
  // The user may have closed it or asked about something else meanwhile.
  if (get().lensQuestion === question) set({ lensQuestion: { names, busy: false, ...result } });
}

function Answer({ question: { names, busy, answer, error } }: { question: LensQuestion }) {
  const t = useT();
  const canExplain = useStore((s) => s.config.ai.backend !== "OnDeviceMl");
  return (
    <section className="answer" aria-label={t("Hỏi AI", "Ask AI")}>
      <div className="row">
        <Sparkles size={16} aria-hidden />
        <b className="grow path">{names[names.length - 1]}</b>
        <IconButton icon={X} label={t("Đóng", "Close")} onClick={() => set({ lensQuestion: null })} />
      </div>
      <div aria-live="polite">
        {busy && <p className="row"><Spinner />{t("Đang hỏi AI", "Asking the AI")}</p>}
        {answer && <>
          <p className="prewrap">{answer.text}</p>
          <small>{t(`${answer.engine} đoán từ đường dẫn và tên bên trong, có thể sai.`, `${answer.engine} guessed this from the path and the names inside. It can be wrong.`)}</small>
        </>}
        {error && <p className="danger-text">{error}</p>}
        {!busy && !answer && !error && !canExplain && <p>{t(
          "Mô hình trên máy chỉ chấm điểm rác, không giải thích được. Chọn Claude CLI, AGY CLI hoặc Local API để hỏi. Khi hỏi, đường dẫn và tên các mục bên trong được gửi cho công cụ bạn chọn.",
          "The on-device model only rates junk and cannot explain. Choose Claude CLI, AGY CLI or a local API to ask. The path and the names inside are sent to the one you choose.")}</p>}
      </div>
      {!busy && !answer && (
        <div className="actions">
          {canExplain && <Button icon={Sparkles} onClick={() => askAi(names)}>{error ? t("Hỏi lại", "Ask again") : t("Hỏi", "Ask")}</Button>}
          {(!canExplain || error) && <Button icon={Settings} onClick={() => set({ screen: "settings", settingsTab: "ai" })}>{t("Chọn công cụ AI", "Choose an AI")}</Button>}
        </div>
      )}
    </section>
  );
}

interface MenuAt { x: number; y: number }
type MenuItem = [label: string, keys: string, act: () => void];

function Browser() {
  const t = useT();
  const sel = useStore((s) => s.lens);
  const sort = useStore((s) => s.lensSort);
  const question = useStore((s) => s.lensQuestion);
  const version = useStore((s) => s.status.lens_version);
  const [folders, setFolders] = useState<LensFolders>({});
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const asked = useRef(new Set<string>());
  const strip = useRef<HTMLDivElement>(null);
  const { path, picked } = sel;
  const columns = lensColumns(sel, folders);

  // Loads the open columns, again when sizes changed. Until then the old content stays visible.
  useEffect(() => {
    for (const names of columns) {
      const key = lensKey(names);
      if (asked.current.has(`${version}:${key}`)) continue;
      asked.current.add(`${version}:${key}`);
      call<LensFolder | null>("lens_open", { names }).then((folder) => {
        if (folder && get().status.lens_version === version) setFolders((f) => ({ ...f, [key]: folder }));
      });
    }
  });
  useEffect(() => {
    const trimmed = trimSelection(sel, folders);
    if (trimmed !== sel) set({ lens: trimmed });
  }, [sel, folders]);
  useEffect(() => {
    strip.current?.scrollTo({ left: strip.current.scrollWidth, behavior: "smooth" });
  }, [columns.length]);

  const parent = path.slice(0, -1);
  const entries = folders[lensKey(parent)]?.entries.filter((e) => picked.includes(e.name)) ?? [];
  const askDelete = (mode: DeleteMode) => {
    setMenu(null);
    if (path.length && entries.length) set({ dialog: { kind: "browsed", folder: parent, entries, mode } });
  };
  const reveal = () => {
    setMenu(null);
    run("reveal", { path: `/${path.join("/")}` });
  };

  const ask = () => {
    setMenu(null);
    askAi(path);
  };
  const copyPath = () => {
    setMenu(null);
    strip.current?.focus({ preventScroll: true });
    const names = shownNames(parent, folders, sort).filter((name) => picked.includes(name));
    call("copy_text", { text: copiedPaths(parent, names) }).then(
      () => toast(names.length > 1 ? t(`Đã sao chép ${names.length} đường dẫn`, `Copied ${names.length} paths`) : t("Đã sao chép đường dẫn", "Path copied")),
      (e) => toast(String(e), true),
    );
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const shown = shownNames(parent, folders, sort);
    // By position: with Option held, the C key types "ç".
    if (e.code === "KeyC" && e.metaKey && e.altKey) copyPath();
    else if (e.key === "Backspace" || e.key === "Delete") askDelete(e.shiftKey ? "PermanentDelete" : "MoveToTrash");
    else if (e.key === "a" && e.metaKey && path.length) set({ lens: { ...sel, picked: shown } });
    else if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.key)) {
      const to = moveLens(path, e.key, folders, sort);
      const extend = e.shiftKey && path.length > 0 && (e.key === "ArrowUp" || e.key === "ArrowDown");
      set({ lens: extend ? pick(sel, parent, to[to.length - 1], "range", shown) : openPath(to) });
    } else return;
    e.preventDefault();
  };
  const onPick = (names: string[], name: string, e: MouseEvent) => {
    strip.current?.focus({ preventScroll: true });
    const mode = e.shiftKey ? "range" : e.metaKey ? "toggle" : "one";
    set({ lens: pick(sel, names, name, mode, shownNames(names, folders, sort)) });
  };
  const onMenu = (names: string[], name: string, e: MouseEvent) => {
    e.preventDefault();
    strip.current?.focus({ preventScroll: true });
    // A right click on a selected entry acts on the whole selection, as in Finder.
    if (lensKey(names) !== lensKey(parent) || !picked.includes(name)) set({ lens: openPath([...names, name]) });
    setMenu({ x: e.clientX, y: e.clientY });
  };

  const root = folders[""];
  if (!root) return null;
  const size = path.length ? sum(entries, (e) => e.size_bytes) : root.size_bytes;
  return (
    <div className="lens">
      <div className="crumbs">
        <nav aria-label={t("Đường dẫn", "Path")}>
          <button type="button" onClick={() => set({ lens: openPath([]) })}>{t("Ổ cứng", "Disk")}</button>
          {(picked.length > 1 ? parent : path).map((name, i) => (
            <span key={i}><ChevronRight size={13} aria-hidden />
              <button type="button" aria-current={i === path.length - 1 || undefined}
                onClick={() => set({ lens: openPath(path.slice(0, i + 1)) })}>{name}</button>
            </span>
          ))}
          {picked.length > 1 && <span className="count">{t(`Đã chọn ${picked.length} mục`, `${picked.length} selected`)}</span>}
        </nav>
        <b>{bytes(size)}</b>
        <Button icon={FolderOpen} onClick={reveal}>{t("Hiện trong Finder", "Show in Finder")}</Button>
        <Button icon={Sparkles} disabled={picked.length !== 1} onClick={ask}
          title={t("Hỏi AI mục này dùng để làm gì", "Ask the AI what this is for")}>{t("Hỏi AI", "Ask AI")}</Button>
        <Button icon={Trash2} disabled={!entries.length} onClick={() => askDelete("MoveToTrash")}>{t("Xóa", "Delete")}</Button>
      </div>
      {question && <Answer question={question} />}
      <div className="columns" ref={strip} tabIndex={0} onKeyDown={onKeyDown}
        aria-label={t("Thư mục, dùng phím mũi tên để di chuyển", "Folders, use the arrow keys to move")}>
        {columns.map((names, i) => {
          const last = i === path.length - 1;
          return (
            <Column key={lensKey(names)} names={names} folder={folders[lensKey(names)]} focused={path[i]}
              picked={last ? picked : path.slice(i, i + 1)} current={last}
              onPick={(name, e) => onPick(names, name, e)} onMenu={(name, e) => onMenu(names, name, e)} />
          );
        })}
      </div>
      {menu && <Menu at={menu} onClose={() => { setMenu(null); strip.current?.focus({ preventScroll: true }); }} items={[
        [t("Hiện trong Finder", "Show in Finder"), "", reveal],
        [t("Sao chép đường dẫn", "Copy path"), "⌥⌘C", copyPath],
        ...(picked.length === 1 ? [[t("Hỏi AI đây là gì", "Ask AI what this is"), "", ask] as MenuItem] : []),
        [t("Đưa vào Thùng rác", "Move to Trash"), "⌫", () => askDelete("MoveToTrash")],
        [t("Xóa vĩnh viễn", "Delete permanently"), "⇧⌫", () => askDelete("PermanentDelete")],
      ]} />}
    </div>
  );
}

function Menu({ at, items, onClose }: { at: MenuAt; items: MenuItem[]; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: at.x, top: at.y });
  useLayoutEffect(() => {
    const { width, height } = ref.current!.getBoundingClientRect();
    setPos({ left: Math.min(at.x, innerWidth - width - 8), top: Math.min(at.y, innerHeight - height - 8) });
    ref.current!.querySelector("button")!.focus();
  }, [at]);
  const onKeyDown = (e: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (e.key === "Escape" || e.key === "Tab") onClose();
    else if (step) {
      const buttons = [...ref.current!.querySelectorAll("button")];
      const from = buttons.indexOf(document.activeElement as HTMLButtonElement);
      buttons[(from + step + buttons.length) % buttons.length].focus();
    } else return;
    e.preventDefault();
  };
  return (
    <div className="menu-back" onMouseDown={(e) => e.target === e.currentTarget && onClose()}
      onContextMenu={(e) => { e.preventDefault(); onClose(); }}>
      <div className="menu" role="menu" ref={ref} style={pos} onKeyDown={onKeyDown}>
        {items.map(([label, keys, act]) => (
          <button key={label} type="button" role="menuitem" onClick={act} onMouseEnter={(e) => e.currentTarget.focus()}>
            <span className="grow">{label}</span><kbd>{keys}</kbd>
          </button>
        ))}
      </div>
    </div>
  );
}

function Column({ names, folder, focused, picked, current, onPick, onMenu }: {
  names: string[]; folder?: LensFolder; focused?: string; picked: string[]; current: boolean;
  onPick: (name: string, e: MouseEvent) => void; onMenu: (name: string, e: MouseEvent) => void;
}) {
  const t = useT();
  const sort = useStore((s) => s.lensSort);
  const scroller = useRef<HTMLDivElement>(null);
  const entries = useMemo(() => sortEntries(folder?.entries ?? [], sort), [folder, sort]);
  const rows = useVirtualizer({
    count: entries.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => 32,
    overscan: 12,
  });
  const queued = useStore((s) => s.queue.keys);
  const at = focused === undefined ? -1 : entries.findIndex((e) => e.name === focused);
  useEffect(() => {
    if (at >= 0) rows.scrollToIndex(at);
  }, [at]);
  return (
    <section className={`column ${current ? "current" : ""}`} aria-label={names[names.length - 1] ?? t("Ổ cứng", "Disk")}>
      <div className="scroll" ref={scroller}>
        {!folder && <p className="hint"><Spinner /></p>}
        {folder?.unreadable && <p className="hint">{t("macOS chưa cho phép đọc thư mục này.", "macOS does not allow reading this folder yet.")}</p>}
        {folder && !folder.unreadable && entries.length === 0 && <p className="hint">{t("Thư mục trống", "Empty folder")}</p>}
        <div style={{ height: rows.getTotalSize(), position: "relative" }}>
          {rows.getVirtualItems().map((row) => {
            const entry = entries[row.index];
            const isFolder = entry.kind === "folder";
            return (
              <button key={row.key} type="button" tabIndex={-1} title={entry.name}
                className={`entry ${queued.includes(`path:${folder!.path.replace(/\/$/, "")}/${entry.name}`) ? "queued" : ""}`}
                aria-current={picked.includes(entry.name) || undefined}
                style={{ transform: `translateY(${row.start}px)` }}
                onClick={(e) => onPick(entry.name, e)} onContextMenu={(e) => onMenu(entry.name, e)}>
                {isFolder ? <Folder size={16} className="folder" aria-hidden /> : <File size={16} aria-hidden />}
                <span className="grow">{entry.name}</span>
                <span className="size">{bytes(entry.size_bytes)}</span>
                {isFolder ? <ChevronRight size={13} aria-hidden /> : <i className="no-chevron" />}
              </button>
            );
          })}
        </div>
      </div>
      {folder && (
        <footer>
          {t(`${count(entries.length)} mục, ${count(folder.file_count)} file`, `${count(entries.length)} items, ${count(folder.file_count)} files`)}
          {folder.not_measured_bytes > 0 && (
            <p title={t("Phần của hệ thống, snapshot, hoặc thư mục macOS chưa cho đọc", "System files, snapshots, or folders macOS does not allow reading")}>
              {t(`Không đo được ${bytes(folder.not_measured_bytes)}`, `${bytes(folder.not_measured_bytes)} not measured`)}
            </p>
          )}
        </footer>
      )}
    </section>
  );
}
