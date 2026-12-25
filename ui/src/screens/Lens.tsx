import { useVirtualizer } from "@tanstack/react-virtual";
import { ChevronLeft, ChevronRight, FolderOpen, Orbit, RefreshCw, Settings, Sparkles, Trash2, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { call } from "../api";
import { BubbleChart, type BubbleItem } from "../bubbles";
import { Button, Checkbox, Empty, Header, IconButton, Segmented, Spinner } from "../components";
import { bytes, count, dateTime, share } from "../format";
import {
  copiedPaths, extend, goBack, goForward, keepExisting, leaveMissing, lensKey, openFolder, sortEntries, step, sum,
  SWIPE_START, targets, toggle, trackSwipe, type LensView,
} from "../logic";
import { get, run, set, toast, useStore, useT, type LensQuestion } from "../store";
import type { DeleteMode, Explanation, LensEntry, LensFolder, LensProgress } from "../types";

export function LensScreen() {
  const t = useT();
  const scanning = useStore((s) => s.status.lens_scanning);
  const updating = useStore((s) => s.status.lens_updating);
  const measured = useStore((s) => s.status.lens_version > 0);
  const measuredAt = useStore((s) => s.status.lens_measured_at);
  const sort = useStore((s) => s.lensSort);
  return (
    <>
      <Header title={"Space Lens"}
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
    <Empty icon={Orbit} title={t("Đi vào từng thư mục, thấy ngay dung lượng", "Step into any folder and see its size")}>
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

interface MenuAt { x: number; y: number; names: string[] }
type MenuItem = [label: string, keys: string, act: () => void];

const go = (change: (view: LensView) => LensView) => set({ lens: change(get().lens) });

function Browser() {
  const t = useT();
  const view = useStore((s) => s.lens);
  const sort = useStore((s) => s.lensSort);
  const question = useStore((s) => s.lensQuestion);
  const version = useStore((s) => s.status.lens_version);
  const [folders, setFolders] = useState<Record<string, LensFolder>>({});
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const [hot, setHot] = useState<string | null>(null);
  const area = useRef<HTMLDivElement>(null);
  const key = lensKey(view.folder);
  const folder = folders[key] as LensFolder | undefined;
  const entries = useMemo(() => sortEntries(folder?.entries ?? [], sort), [folder, sort]);
  const shown = useMemo(() => entries.map((e) => e.name), [entries]);

  // Reads the folder each time it is shown. Until the answer is here, its last known content is.
  useEffect(() => {
    let current = true;
    setHot(null);
    call<LensFolder | null>("lens_open", { names: view.folder }).then((read) => {
      if (!current) return;
      if (read) setFolders((f) => ({ ...f, [key]: read }));
      else if (view.folder.length) go(leaveMissing);
    }, (e) => toast(String(e), true));
    return () => { current = false; };
  }, [key, version]);
  useEffect(() => {
    if (folder) go((v) => keepExisting(v, folder.entries.map((e) => e.name)));
  }, [folder]);

  const focus = () => area.current?.focus({ preventScroll: true });
  useEffect(focus, []);

  // On the window, so that they work wherever the focus is.
  useEffect(() => {
    let swipe = SWIPE_START;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (!e.metaKey || get().dialog) return;
      // By position: some keyboard layouts have no bracket on these keys.
      if (e.code === "BracketLeft") go(goBack);
      else if (e.code === "BracketRight") go(goForward);
      else return;
      e.preventDefault();
    };
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || get().dialog) return;
      // Without "natural" scrolling the fingers move the other way.
      const flipped = (e as { webkitDirectionInvertedFromDevice?: boolean }).webkitDirectionInvertedFromDevice === false;
      swipe = trackSwipe(swipe, flipped ? -e.deltaX : e.deltaX, e.deltaY, e.timeStamp);
      if (swipe.go) go(swipe.go === "back" ? goBack : goForward);
    };
    addEventListener("keydown", onKey);
    addEventListener("wheel", onWheel, { passive: true });
    return () => {
      removeEventListener("keydown", onKey);
      removeEventListener("wheel", onWheel);
    };
  }, []);

  const open = (name: string) => go((v) => openFolder(v, [...v.folder, name]));
  const askDelete = (names: string[], mode: DeleteMode) => {
    const chosen = entries.filter((e) => names.includes(e.name));
    if (chosen.length) set({ dialog: { kind: "browsed", folder: view.folder, entries: chosen, mode } });
  };
  // With nothing chosen, these three are about the folder itself.
  const reveal = (names: string[]) => run("reveal", { path: copiedPaths(view.folder, names.slice(0, 1)) });
  const ask = (names: string[]) => askAi([...view.folder, ...names]);
  const copyPath = (names: string[]) => {
    call("copy_text", { text: copiedPaths(view.folder, shown.filter((n) => names.includes(n))) }).then(
      () => toast(names.length > 1 ? t(`Đã sao chép ${names.length} đường dẫn`, `Copied ${names.length} paths`) : t("Đã sao chép đường dẫn", "Path copied")),
      (e) => toast(String(e), true),
    );
  };

  const chosen = targets(view);
  const onKeyDown = (e: KeyboardEvent) => {
    // Buttons and checkboxes handle these themselves.
    if (e.target !== area.current && ["Enter", " "].includes(e.key)) return;
    const entry = entries.find((x) => x.name === view.cursor);
    if (e.code === "KeyC" && e.metaKey && e.altKey) copyPath(chosen); // by position: Option+C types "ç"
    else if (e.key === "Backspace" || e.key === "Delete") askDelete(chosen, e.shiftKey ? "PermanentDelete" : "MoveToTrash");
    else if (e.key === "a" && e.metaKey) set({ lens: { ...view, picked: shown } });
    else if (e.key === "Escape") set({ lens: { ...view, picked: [] } });
    else if (e.key === " " && entry) set({ lens: toggle(view, entry.name) });
    else if (e.key === "ArrowLeft" || (e.key === "ArrowUp" && e.metaKey)) go((v) => openFolder(v, v.folder.slice(0, -1)));
    else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      const to = step(view.cursor, e.key === "ArrowUp" ? -1 : 1, shown);
      if (to !== null) set({ lens: e.shiftKey ? extend(view, to, shown) : { ...view, cursor: to } });
    } else if (e.key === "ArrowRight" || e.key === "Enter") {
      if (entry?.kind === "folder") open(entry.name);
      else if (!entry && shown.length) set({ lens: { ...view, cursor: shown[0] } });
    } else return;
    e.preventDefault();
  };
  const onClick = (entry: LensEntry, e: MouseEvent) => {
    focus();
    if (e.shiftKey) set({ lens: extend(view, entry.name, shown) });
    else if (e.metaKey || entry.kind === "file") set({ lens: toggle(view, entry.name) });
    else open(entry.name);
  };
  const onMenu = (entry: LensEntry, e: MouseEvent) => {
    e.preventDefault();
    // A right click on a ticked entry acts on all ticked ones, as in Finder.
    const names = view.picked.includes(entry.name) ? view.picked : [entry.name];
    set({ lens: { ...view, cursor: entry.name } });
    setMenu({ x: e.clientX, y: e.clientY, names });
  };
  const closeMenu = () => {
    setMenu(null);
    focus();
  };
  const item = (label: string, keys: string, act: (names: string[]) => void): MenuItem =>
    [label, keys, () => { closeMenu(); act(menu!.names); }];

  const pickedSize = sum(entries.filter((e) => view.picked.includes(e.name)), (e) => e.size_bytes);
  const parts = { hot, view, onHover: setHot, onClick, onMenu };
  return (
    <div className="lens" ref={area} tabIndex={-1} onKeyDown={onKeyDown}>
      <div className="crumbs">
        <div className="history">
          <button type="button" disabled={!view.back.length} onClick={() => go(goBack)}
            aria-label={t("Quay lại", "Back")} title={t("Quay lại (⌘[ hoặc vuốt hai ngón sang phải)", "Back (⌘[ or swipe right with two fingers)")}><ChevronLeft size={18} aria-hidden /></button>
          <button type="button" disabled={!view.forward.length} onClick={() => go(goForward)}
            aria-label={t("Đi tới", "Forward")} title={t("Đi tới (⌘] hoặc vuốt hai ngón sang trái)", "Forward (⌘] or swipe left with two fingers)")}><ChevronRight size={18} aria-hidden /></button>
        </div>
        <nav aria-label={t("Đường dẫn", "Path")}>
          {[t("Ổ cứng", "Disk"), ...view.folder].map((name, i) => (
            <span key={i}>{i > 0 && <ChevronRight size={13} aria-hidden />}
              <button type="button" aria-current={i === view.folder.length ? "page" : undefined}
                onClick={() => go((v) => openFolder(v, v.folder.slice(0, i)))}>{name}</button>
            </span>
          ))}
        </nav>
        {folder && <b>{bytes(folder.size_bytes)}</b>}
      </div>
      {question && <Answer question={question} />}
      {!folder ? <div className="split"><p className="hint"><Spinner /></p></div>
        : folder.unreadable ? <div className="empty"><p>{t("macOS chưa cho phép đọc thư mục này.", "macOS does not allow reading this folder yet.")}</p></div>
        : !entries.length ? <div className="empty"><p>{t("Thư mục trống", "Empty folder")}</p></div>
        : (
          <div className="split" key={key}>
            <List folder={folder} entries={entries} {...parts} />
            <Chart folder={folder} {...parts} />
          </div>
        )}
      <footer className="page-foot">
        <p className="grow" aria-live="polite">
          {view.picked.length
            ? <>{t(`Đã chọn ${count(view.picked.length)} mục, `, `${count(view.picked.length)} selected, `)}<b>{bytes(pickedSize)}</b></>
            : folder && t(`${count(entries.length)} mục, ${count(folder.file_count)} file`, `${count(entries.length)} items, ${count(folder.file_count)} files`)}
          {!view.picked.length && folder && folder.not_measured_bytes > 0 && (
            <span title={t("Phần của hệ thống, snapshot, hoặc thư mục macOS chưa cho đọc", "System files, snapshots, or folders macOS does not allow reading")}>
              {t(`. Không đo được ${bytes(folder.not_measured_bytes)}`, `. ${bytes(folder.not_measured_bytes)} not measured`)}
            </span>
          )}
        </p>
        <Button icon={FolderOpen} onClick={() => reveal(chosen)}>{t("Hiện trong Finder", "Show in Finder")}</Button>
        <Button icon={Sparkles} disabled={chosen.length > 1 || (!chosen.length && !view.folder.length)} onClick={() => ask(chosen)}
          title={t("Hỏi AI mục này dùng để làm gì", "Ask the AI what this is for")}>{t("Hỏi AI", "Ask AI")}</Button>
        <Button icon={Trash2} variant={view.picked.length ? "danger" : "plain"} disabled={!view.picked.length}
          onClick={() => askDelete(view.picked, "MoveToTrash")}>{t("Xóa", "Delete")}</Button>
      </footer>
      {menu && <Menu at={menu} onClose={closeMenu} items={[
        item(t("Hiện trong Finder", "Show in Finder"), "", reveal),
        item(t("Sao chép đường dẫn", "Copy path"), "⌥⌘C", copyPath),
        ...(menu.names.length === 1 ? [item(t("Hỏi AI đây là gì", "Ask AI what this is"), "", ask)] : []),
        item(t("Đưa vào Thùng rác", "Move to Trash"), "⌫", (names) => askDelete(names, "MoveToTrash")),
        item(t("Xóa vĩnh viễn", "Delete permanently"), "⇧⌫", (names) => askDelete(names, "PermanentDelete")),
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

interface PartProps {
  folder: LensFolder;
  view: LensView;
  /** The entry under the pointer, lit up in the list and in the chart. */
  hot: string | null;
  onHover: (name: string | null) => void;
  onClick: (entry: LensEntry, e: MouseEvent) => void;
  onMenu: (entry: LensEntry, e: MouseEvent) => void;
}

const FolderArt = ({ size }: { size: number }) => (
  <svg className="folder-art" width={size} height={size * 0.8} viewBox="0 0 40 32" aria-hidden>
    <path className="flap" d="M4 1h10.5a4 4 0 0 1 2.9 1.2L19.6 4.5H36a4 4 0 0 1 4 4V20H0V5a4 4 0 0 1 4-4Z" />
    <rect y="8" width="40" height="24" rx="4" />
  </svg>
);

function FileArt({ name }: { name: string }) {
  const ext = /[^.]\.([a-z0-9]{1,4})$/i.exec(name)?.[1];
  return <span className="file-art" aria-hidden>{ext}</span>;
}

function List({ folder, entries, view, hot, onHover, onClick, onMenu }: PartProps & { entries: LensEntry[] }) {
  const t = useT();
  const queued = useStore((s) => s.queue.keys);
  const scroller = useRef<HTMLDivElement>(null);
  const rows = useVirtualizer({ count: entries.length, getScrollElement: () => scroller.current, estimateSize: () => 58, overscan: 8 });
  const at = view.cursor === null ? -1 : entries.findIndex((e) => e.name === view.cursor);
  useEffect(() => {
    if (at >= 0) rows.scrollToIndex(at);
  }, [at]);
  const measured = folder.size_bytes - folder.not_measured_bytes;
  return (
    <div className="scroll lens-list" ref={scroller} onMouseLeave={() => onHover(null)}>
      <div role="list" style={{ height: rows.getTotalSize(), position: "relative" }}>
        {rows.getVirtualItems().map((row) => {
          const entry = entries[row.index];
          const { name } = entry;
          const state = [
            "entry", hot === name && "hot", view.cursor === name && "cursor", view.picked.includes(name) && "picked",
            queued.includes(`path:${folder.path.replace(/\/$/, "")}/${name}`) && "queued",
          ].filter(Boolean).join(" ");
          return (
            <div key={name} role="listitem" className={state} style={{ transform: `translateY(${row.start}px)` }}
              onMouseEnter={() => onHover(name)} onContextMenu={(e) => onMenu(entry, e)}>
              <Checkbox checked={view.picked.includes(name)} label={t(`Chọn ${name}`, `Select ${name}`)}
                onChange={() => go((v) => toggle(v, name))} />
              <button type="button" tabIndex={-1} title={name} onClick={(e) => onClick(entry, e)}>
                <span className="art">{entry.kind === "folder" ? <FolderArt size={36} /> : <FileArt name={name} />}</span>
                <span className="item-text">
                  <span>{name}</span>
                  <small>{share(entry.size_bytes, measured)}{entry.file_count !== null && t(`, ${count(entry.file_count)} file`, `, ${count(entry.file_count)} files`)}</small>
                </span>
                <span className="size">{bytes(entry.size_bytes)}</span>
                {entry.kind === "folder" ? <ChevronRight size={15} aria-hidden /> : <i className="no-chevron" />}
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}

function Chart({ folder, view, hot, onHover, onClick, onMenu }: PartProps) {
  const t = useT();
  const items = useMemo(() => folder.entries.map((e): BubbleItem => ({
    id: e.name, name: e.name, size_bytes: e.size_bytes,
    ...(e.kind === "folder" ? { tone: "teal", art: (size) => <FolderArt size={size} /> } : { tone: "violet" }),
  })), [folder]);
  const entry = (name: string) => folder.entries.find((e) => e.name === name)!;
  return (
    <BubbleChart items={items} legend={[["teal", t("Thư mục", "Folders")], ["violet", t("File", "Files")]]}
      hot={hot} picked={(name) => view.picked.includes(name)} onHover={onHover}
      onClick={(name, e) => onClick(entry(name), e)} onMenu={(name, e) => onMenu(entry(name), e)} />
  );
}
