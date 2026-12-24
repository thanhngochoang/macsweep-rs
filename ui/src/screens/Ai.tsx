import { FolderOpen, FolderSearch, Settings, Sparkles } from "lucide-react";
import { useState } from "react";
import { call } from "../api";
import { Button, Empty, Header, Tag } from "../components";
import { bytes, verdictLabel, verdictTone } from "../format";
import { byVerdict } from "../logic";
import { set, run, useStore, useT } from "../store";
import type { AdhocResult, Analysis } from "../types";
import { Teach } from "./Clean";

export function AiScreen() {
  const t = useT();
  const report = useStore((s) => s.report);
  const analyses = useStore((s) => s.analyses);
  const busy = useStore((s) => s.status.ai_busy.length);
  const learning = useStore((s) => s.config.ai.enable_online_learning);
  const items = new Map(report?.items.map((i) => [i.id, i]));
  const size = (a: Analysis) => items.get(a.item_id)?.size_bytes ?? 0;
  const list = Object.values(analyses).filter((a) => items.has(a.item_id)).sort((a, b) => byVerdict(a, b) || size(b) - size(a));
  return (
    <>
      <Header title={t("Phân loại AI", "AI classifier")} sub={<Engine />}>
        <Button icon={Settings} onClick={() => set({ screen: "settings", settingsTab: "ai" })}>{t("Cấu hình", "Configure")}</Button>
        <Button variant="primary" icon={Sparkles} busy={busy > 0} disabled={!report}
          onClick={() => run("analyze", { ids: [...items.keys()] })}>
          {busy ? t(`Còn ${busy} mục`, `${busy} left`) : t("Phân tích mọi mục", "Analyze all items")}
        </Button>
      </Header>
      <div className="body scroll page">
        <Inspect />
        <MeasureFirst />
        {list.length === 0 ? (
          <Empty icon={Sparkles} title={t("Chưa có đánh giá nào", "No assessments yet")}>
            <p>{t("Quét máy trước, rồi phân tích các mục tìm được.", "Scan this Mac first, then analyze what it finds.")}</p>
          </Empty>
        ) : (
          <section className="card">
            <h2>{t(`${list.length} mục đã đánh giá`, `${list.length} items assessed`)}</h2>
            {list.map((a) => (
              <article className="verdict" key={a.item_id}>
                <div className="section-head"><b>{items.get(a.item_id)?.name}</b>
                  <span className="size">{bytes(size(a))}</span></div>
                <VerdictText analysis={a} />
                {learning && <div className="actions"><Teach id={a.item_id} /></div>}
              </article>
            ))}
          </section>
        )}
      </div>
    </>
  );
}

/** Projects are found in the measured disk, so without it the list misses them. */
function MeasureFirst() {
  const t = useT();
  const measured = useStore((s) => s.status.lens_version > 0);
  const scanning = useStore((s) => s.status.lens_scanning);
  if (measured) return null;
  return (
    <section className="card">
      <h2>{t("Tìm thư mục nặng do nhiều file nhỏ", "Find folders made heavy by many small files")}</h2>
      <p>{t(
        "Đo ổ cứng để AI cộng dồn node_modules, target, build, bin/obj của từng dự án và đánh giá cả nhóm.",
        "Measure the disk so the classifier can add up node_modules, target, build and bin/obj per project and assess them together.",
      )}</p>
      <div className="actions">
        <Button icon={FolderSearch} busy={scanning} onClick={() => run("lens_scan", { fromScratch: false })}>
          {scanning ? t("Đang đo", "Measuring") : t("Đo ổ cứng", "Measure the disk")}
        </Button>
      </div>
    </section>
  );
}

function Engine() {
  const t = useT();
  const ai = useStore((s) => s.config.ai);
  const learned = useStore((s) => s.status.feedback_count);
  return {
    OnDeviceMl: <>{t(`Chạy trên máy, không cần mạng. Đã học ${learned} phản hồi của bạn.`, `Runs on this Mac, offline. Learned from ${learned} of your answers.`)}</>,
    LocalHttpApi: <>Local API, {ai.api_model}</>,
    ClaudeCodeCli: <>Claude CLI</>,
    AgyCli: <>AGY CLI</>,
  }[ai.backend];
}

function VerdictText({ analysis: a }: { analysis: Analysis }) {
  const t = useT();
  return <>
    <p className="row"><Tag tone={verdictTone(a.verdict)}>{verdictLabel(a.verdict, t)}</Tag>
      <small>{t(`chắc ${a.confidence_pct}%`, `${a.confidence_pct}% sure`)}</small></p>
    <p>{a.reason}</p>
    <p>{a.recommended_action}</p>
  </>;
}

function Inspect() {
  const t = useT();
  const [path, setPath] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<AdhocResult | null>(null);
  const [error, setError] = useState("");
  const inspect = async () => {
    setBusy(true);
    setError("");
    setResult(null);
    try {
      setResult(await call<AdhocResult>("inspect_path", { path }));
    } catch (e) {
      setError(String(e));
    }
    setBusy(false);
  };
  return (
    <form className="card" onSubmit={(e) => { e.preventDefault(); inspect(); }}>
      <h2>{t("Hỏi về một file hoặc thư mục", "Ask about any file or folder")}</h2>
      <div className="field-row">
        <input className="input grow" value={path} onChange={(e) => setPath(e.target.value)} spellCheck={false}
          aria-label={t("Đường dẫn", "Path")} placeholder="~/Library/Caches/..." />
        <Button icon={FolderOpen} onClick={async () => {
          const picked = await call<string | null>("pick_folder");
          if (picked) setPath(picked);
        }}>{t("Chọn thư mục", "Choose folder")}</Button>
        <Button type="submit" busy={busy} disabled={!path.trim()}>{t("Kiểm tra", "Check")}</Button>
      </div>
      {error && <p className="danger-text" role="alert">{error}</p>}
      {result && (
        <article className="verdict">
          <div className="section-head"><span className="path">{result.path}</span><span className="size">{bytes(result.size_bytes)}</span></div>
          <VerdictText analysis={result.analysis} />
        </article>
      )}
    </form>
  );
}
