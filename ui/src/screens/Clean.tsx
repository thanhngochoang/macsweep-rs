import {
  AppWindow, BrainCircuit, ChevronRight, CodeXml, Cog, Container, Folder, FolderOpen, Hammer, LoaderCircle, MonitorSmartphone, Package,
  RefreshCw, Settings, SparklesIcon, Trash2, TriangleAlert, type LucideIcon,
} from "lucide-react";
import { useMemo, useState } from "react";
import { BubbleChart, type BubbleItem, type BubbleTone } from "../bubbles";
import { Button, Checkbox, Detail, Empty, Header, SearchField, Segmented, Select, Tag } from "../components";
import { cleanItems } from "../dialogs";
import { age, bytes, categoryLabel, count, safetyLabel, safetyTone, verdictLabel, verdictTone, type T, type Tone } from "../format";
import { canClean, isInUse, isSelected, isStale, isSystemManaged, selectSafe, sum, visibleItems } from "../logic";
import { get, run, set, useStore, useT } from "../store";
import type { Analysis, Category, Report, Safety, ScanItem } from "../types";

const useQueued = () => {
  const keys = useStore((s) => s.queue.keys);
  return new Set(keys);
};

export function CleanScreen() {
  const t = useT();
  const report = useStore((s) => s.report);
  const scanning = useStore((s) => s.status.scanning);
  const queueIdle = useStore((s) => s.queue.running === null);
  return (
    <>
      <Header title={t("Nặng & cũ", "Large & Old")}
        sub={report && t(`${report.items.length} mục, quét lúc ${clock(report)}`, `${report.items.length} items, scanned at ${clock(report)}`)}>
        <Button icon={RefreshCw} busy={scanning} disabled={!queueIdle} onClick={() => run("start_scan")}>
          {scanning ? t("Đang quét", "Scanning") : t("Quét lại", "Rescan")}
        </Button>
      </Header>
      {report ? <Results report={report} /> : scanning ? (
        <div className="body skeletons" aria-label={t("Đang quét", "Scanning")}>
          <i /><i /><i /><i />
        </div>
      ) : (
        <Empty icon={SparklesIcon} title={t("Tìm những gì có thể dọn", "Find what can be cleaned")}>
          <p>{t("Quét cache lập trình, build cũ, Docker, máy ảo và dữ liệu ứng dụng. Chưa xóa gì cho tới khi bạn bấm dọn.",
                "Looks at dev caches, old builds, Docker, virtual machines and app data. Nothing is deleted until you say so.")}</p>
          <Button variant="primary" onClick={() => run("start_scan")}>{t("Quét máy", "Scan this Mac")}</Button>
        </Empty>
      )}
    </>
  );
}

const clock = (r: Report) => new Date(r.scanned_at).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });

const TONES: Record<Safety, BubbleTone> = { Safe: "green", Review: "amber", Caution: "red" };
const ICONS: Record<Category, LucideIcon> = {
  DevCache: Package, Docker: Container, VirtualMachine: MonitorSmartphone, IdeAndEditor: CodeXml, AiModels: BrainCircuit,
  BrowserAndApp: AppWindow, ProjectBuild: Hammer, SystemLeftover: Cog, Custom: Folder,
};

function Results({ report }: { report: Report }) {
  const t = useT();
  const { filter, itemSort, itemSearch, itemId, choices, config } = useStore((s) => s);
  const queued = useQueued();
  const [hot, setHot] = useState<string | null>(null);
  const items = useMemo(() => visibleItems(report.items, filter, itemSearch, itemSort, config.stale_days_threshold),
    [report, filter, itemSearch, itemSort, config.stale_days_threshold]);
  const bubbles = useMemo(() => items.map((i): BubbleItem => {
    const Icon = ICONS[i.category];
    return { id: i.id, name: i.name, size_bytes: i.size_bytes, tone: TONES[i.safety], art: (size) => <Icon size={size * 0.7} strokeWidth={1.4} aria-hidden /> };
  }), [items]);
  const inspected = items.find((i) => i.id === itemId);
  const group = { items, shown: inspected?.id, hot, onHover: setHot };
  return <>
    <DiskSummary report={report} />
    <div className="toolbar">
      <Segmented label={t("Lọc", "Filter")} value={filter} onChange={(v) => set({ filter: v })}
        options={[["all", t("Tất cả", "All")], ["safe", t("An toàn", "Safe")], ["review", t("Cân nhắc", "Review")],
          ["stale", t("Lâu chưa dùng", "Stale")]]} />
      <SearchField value={itemSearch} onChange={(v) => set({ itemSearch: v })}
        placeholder={t("Tìm kiếm", "Search")} />
      <Select label={t("Sắp xếp", "Sort")} value={itemSort} onChange={(v) => set({ itemSort: v })}
        options={[["size", t("Dung lượng", "Size")], ["oldest", t("Lâu chưa dùng", "Oldest")], ["safest", t("An toàn nhất", "Safest")]]} />
    </div>
    <div className="split">
      <div className="scroll list" onMouseLeave={() => setHot(null)}>
        {items.length === 0 && (
          <p className="hint">{t("Không có mục nào khớp.", "No matching items.")}</p>
        )}
        <Group safety="Safe" title={t("An toàn để dọn", "Safe to clean")} {...group} />
        <Group safety="Review" title={t("Nên xem trước", "Review first")} {...group} />
        <Group safety="Caution" title={t("Hệ thống và quản trị", "System and admin")} {...group} />
      </div>
      {inspected ? <Inspector item={inspected} /> : (
        <BubbleChart items={bubbles} hot={hot} onHover={setHot} onClick={(id) => set({ itemId: id })}
          picked={(id) => isSelected(items.find((i) => i.id === id)!, choices, queued)}
          legend={[["green", t("An toàn", "Safe")], ["amber", t("Cân nhắc", "Review")], ["red", t("Thận trọng", "Caution")]]} />
      )}
    </div>
    <SelectionBar report={report} />
  </>;
}

function SelectionBar({ report }: { report: Report }) {
  const t = useT();
  const scanning = useStore((s) => s.status.scanning);
  const choices = useStore((s) => s.choices);
  const queued = useQueued();
  const selected = report.items.filter((i) => isSelected(i, choices, queued));
  const clean = () =>
    get().config.confirm_before_delete ? set({ dialog: { kind: "clean", items: selected } }) : cleanItems(selected);
  return (
    <footer className="page-foot">
      <p className="grow" aria-live="polite">
        {selected.length
          ? <>{t(`Đã chọn ${selected.length} mục, `, `${selected.length} selected, `)}<b>{bytes(sum(selected, (i) => i.size_bytes))}</b></>
          : t("Chưa chọn mục nào", "Nothing selected")}
      </p>
      <Button variant="ghost" onClick={() =>
        set({ choices: selectSafe(report.items, get().config.protect_active_processes) })}>
        {t("Chọn mục an toàn", "Select safe items")}
      </Button>
      <Button variant="ghost" disabled={!selected.length} onClick={() =>
        set({ choices: Object.fromEntries(report.items.map((i) => [i.id, false])) })}>
        {t("Bỏ chọn hết", "Clear selection")}
      </Button>
      <Button variant="primary" icon={Trash2} disabled={selected.length === 0 || scanning} onClick={clean}>
        {t("Dọn mục đã chọn", "Clean selected")}
      </Button>
    </footer>
  );
}

function DiskSummary({ report: { disk, items } }: { report: Report }) {
  const t = useT();
  const safe = sum(items.filter((i) => i.safety === "Safe"), (i) => i.size_bytes);
  const found = sum(items, (i) => i.size_bytes);
  const parts: [string, string, number][] = [
    ["other", t("Đang dùng", "In use"), Math.max(disk.used_bytes - found, 0)],
    ["review", t("Nên xem trước", "Review first"), found - safe],
    ["safe", t("An toàn để dọn", "Safe to clean"), safe],
    ["free", t("Còn trống", "Free"), disk.available_bytes],
  ];
  return (
    <section className="summary" aria-label={t("Dung lượng ổ đĩa", "Disk usage")}>
      <p><strong>{bytes(found)}</strong> {t("có thể dọn trên ổ", "can be cleaned on a disk of")} {bytes(disk.total_bytes)}</p>
      <div className="stack" aria-hidden>
        {parts.map(([k, , n]) => <i key={k} className={k} style={{ flexGrow: n / disk.total_bytes }} />)}
      </div>
      <ul className="legend">
        {parts.map(([k, label, n]) => <li key={k}><i className={k} />{label} <b>{bytes(n)}</b></li>)}
      </ul>
    </section>
  );
}

function Group({ safety, title, items: all, shown, hot, onHover }: {
  safety: Safety; title: string; items: ScanItem[]; shown?: string; hot: string | null; onHover: (id: string) => void;
}) {
  const t = useT();
  const folded = useStore((s) => s.folded);
  const choices = useStore((s) => s.choices);
  const queued = useQueued();
  const items = all.filter((i) => i.safety === safety);
  if (!items.length) return null;
  const open = !folded[safety];
  const can = items.filter((i) => canClean(i) && !queued.has(`item:${i.id}`));
  const allOn = can.length > 0 && can.every((i) => isSelected(i, choices, queued));
  return (
    <section className="group">
      <div className="group-head">
        {can.length > 0 ? (
          <Checkbox label={t(`Chọn cả nhóm ${title}`, `Select all in ${title}`)} checked={allOn}
            onChange={(on) => set({ choices: { ...choices, ...Object.fromEntries(can.map((i) => [i.id, on])) } })} />
        ) : <i className="no-check" />}
        <button type="button" className="fold" aria-expanded={open}
          onClick={() => set({ folded: { ...folded, [safety]: open } })}>
          <ChevronRight size={15} aria-hidden /><i className={`dot ${safetyTone(safety)}`} />
          <h2>{title}</h2><span>{items.length}</span>
        </button>
        <b>{bytes(sum(items, (i) => i.size_bytes))}</b>
      </div>
      {open && items.map((i) => (
        <ItemRow key={i.id} item={i} active={i.id === shown} hot={i.id === hot} onHover={onHover} queued={queued.has(`item:${i.id}`)}
          selected={isSelected(i, choices, queued)} />
      ))}
    </section>
  );
}

function ItemRow({ item, active, hot, queued, selected, onHover }: {
  item: ScanItem; active: boolean; hot: boolean; queued: boolean; selected: boolean; onHover: (id: string) => void;
}) {
  const t = useT();
  const analysis = useStore((s) => s.analyses[item.id]);
  const stale = useStore((s) => isStale(item, s.config.stale_days_threshold));
  const status = itemStatus(item, queued, analysis, t);
  const Icon = ICONS[item.category];
  return (
    <div className={`item ${active ? "active" : ""} ${hot ? "hot" : ""} ${queued ? "queued" : ""}`} onMouseEnter={() => onHover(item.id)}>
      <Checkbox label={t(`Chọn ${item.name}`, `Select ${item.name}`)} checked={selected} disabled={!canClean(item) || queued}
        onChange={(on) => set({ choices: { ...get().choices, [item.id]: on } })} />
      <button type="button" className="item-main" title={item.name} aria-current={active || undefined}
        onClick={() => set({ itemId: active ? null : item.id })}>
        <span className={`tile ${TONES[item.safety]}`} aria-hidden><Icon size={20} strokeWidth={1.8} /></span>
        <span className="item-text">
          <b>{item.name}</b>
          <small>{status && <><b className={`status ${status[0]}`}>{status[1]}</b>, </>}{categoryLabel(item.category, t)}, <span className={stale ? "warn-text" : undefined}>{age(item.days_since_used, t).toLowerCase()}</span></small>
        </span>
        <span className="size">{bytes(item.size_bytes)}</span>
      </button>
    </div>
  );
}

/** The one thing most worth knowing about an item. */
function itemStatus(item: ScanItem, queued: boolean, analysis: Analysis | undefined, t: T): [Tone, string] | null {
  if (queued) return ["info", t("Trong hàng đợi", "Queued")];
  if (isSystemManaged(item)) return ["muted", t("macOS quản lý", "Managed by macOS")];
  if (isInUse(item)) return ["danger", t("Đang chạy", "In use")];
  if (item.requires_admin) return ["warn", t("Cần quyền admin", "Needs admin")];
  if (analysis?.verdict === "KeepInUse") return ["info", t("Nên giữ", "Keep")];
  return null;
}

function Inspector({ item }: { item: ScanItem }) {
  const t = useT();
  const analysis = useStore((s) => s.analyses[item.id]);
  const busy = useStore((s) => s.status.ai_busy.includes(item.id));
  const learning = useStore((s) => s.config.ai.enable_online_learning);
  const queued = useStore((s) => s.queue.keys.includes(`item:${item.id}`));
  const managed = isSystemManaged(item);
  return (
    <Detail key={item.id} label={item.name} closeLabel={t("Về biểu đồ", "Back to the chart")} onClose={() => set({ itemId: null })}>
      <Tag tone={safetyTone(item.safety)}>{safetyLabel(item.safety, t)}</Tag>
      <h2>{item.name}</h2>
      <p className="big">{bytes(item.size_bytes)}</p>
      <p>{t(item.description_vi, item.description_en)}</p>
      <p className="path">{item.display_path}</p>
      <div className="actions">
        <Button icon={FolderOpen} onClick={() => run("reveal", { path: item.display_path })}>
          {t("Hiện trong Finder", "Show in Finder")}
        </Button>
        {managed ? (
          <Button icon={Settings} onClick={() => run("open_item_settings", { id: item.id })}>
            {t("Mở Cài đặt hệ thống", "Open System Settings")}
          </Button>
        ) : (
          <Button variant="ghost" icon={TriangleAlert} disabled={queued} onClick={() => set({ dialog: { kind: "force", item } })}>
            {t("Buộc xóa", "Force delete")}
          </Button>
        )}
      </div>
      <dl>
        <dt>{t("Dùng lần cuối", "Last used")}</dt><dd>{age(item.days_since_used, t)}</dd>
        <dt>{t("Số file", "Files")}</dt><dd>{count(item.file_count)}</dd>
        <dt>{t("Dùng bởi", "Used by")}</dt><dd>{item.used_by_summary || t("Không rõ", "Unknown")}</dd>
        {isInUse(item) && <>
          <dt>{t("Đang chạy", "Running")}</dt>
          <dd>{item.active_processes.map((p) => `${p.name} (PID ${p.pid})`).join(", ")}</dd>
        </>}
      </dl>
      <section>
        <h3>{t("Đánh giá của AI", "AI assessment")}</h3>
        {busy && <p className="row"><LoaderCircle size={15} className="spin" aria-hidden />{t("Đang phân tích", "Analyzing")}</p>}
        {!busy && analysis && <>
          <p className="row"><Tag tone={verdictTone(analysis.verdict)}>{verdictLabel(analysis.verdict, t)}</Tag>
            <small>{t(`chắc ${analysis.confidence_pct}%`, `${analysis.confidence_pct}% sure`)}</small></p>
          <p>{analysis.reason}</p>
          <p>{analysis.recommended_action}</p>
          <small>{analysis.engine_used}</small>
        </>}
        {!busy && (
          <div className="actions">
            {analysis && learning && <Teach id={item.id} />}
            <Button variant="ghost" onClick={() => run("analyze", { ids: [item.id] })}>
              {analysis ? t("Phân tích lại", "Analyze again") : t("Phân tích", "Analyze")}
            </Button>
          </div>
        )}
      </section>
      {item.top_children.length > 0 && (
        <section>
          <h3>{t("Bên trong", "Inside")}</h3>
          <ul className="lines">
            {item.top_children.map((c) => <li key={c.path} title={c.path}><span>{c.name}</span><b>{bytes(c.size_bytes)}</b></li>)}
          </ul>
        </section>
      )}
    </Detail>
  );
}

/** Feedback the on-device model learns from. */
export function Teach({ id }: { id: string }) {
  const t = useT();
  return <>
    <Button onClick={() => run("teach", { id, isJunk: true })}>{t("Đúng là rác", "It is junk")}</Button>
    <Button onClick={() => run("teach", { id, isJunk: false })}>{t("Luôn giữ", "Always keep")}</Button>
  </>;
}
