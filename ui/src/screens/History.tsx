import { ChevronRight, CircleCheck, Clock, TriangleAlert } from "lucide-react";
import { Empty, Header, Tag } from "../components";
import { bytes } from "../format";
import { sum } from "../logic";
import { useStore, useT } from "../store";

export function HistoryScreen() {
  const t = useT();
  const history = useStore((s) => s.history);
  const total = bytes(sum(history, (r) => r.reclaimed_bytes));
  return (
    <>
      <Header title={t("Lịch sử", "History")}
        sub={history.length > 0 && t(`Thu hồi ${total} qua ${history.length} lần dọn`, `${total} reclaimed in ${history.length} cleanups`)} />
      {history.length === 0 ? (
        <Empty icon={Clock} title={t("Chưa dọn lần nào", "No cleanups yet")}>
          <p>{t("Mỗi lần dọn sẽ được ghi lại ở đây.", "Every cleanup is recorded here.")}</p>
        </Empty>
      ) : (
        <div className="body scroll page">
          <section className="card rows">
            {history.map((r) => (
              <details key={r.timestamp}>
                <summary>
                  <ChevronRight size={15} aria-hidden />
                  <span className="grow">{new Date(r.timestamp).toLocaleString(t("vi-VN", "en-GB"), { dateStyle: "medium", timeStyle: "short" })}</span>
                  {r.failed > 0 && <Tag tone="danger">{t(`${r.failed} lỗi`, `${r.failed} failed`)}</Tag>}
                  <Tag tone="muted">{r.delete_mode === "MoveToTrash" ? t("Vào Thùng rác", "To Trash") : t("Xóa vĩnh viễn", "Permanent")}</Tag>
                  <span className="size">{bytes(r.reclaimed_bytes)}</span>
                </summary>
                <ul className="results">
                  {r.details.map((d, i) => (
                    <li key={i} className={d.success ? "safe" : "danger"}>
                      {d.success ? <CircleCheck size={15} aria-hidden /> : <TriangleAlert size={15} aria-hidden />}
                      <span className="grow"><b>{d.name}</b><small>{d.message}</small></span>
                      <span className="size">{bytes(d.estimated_bytes)}</span>
                    </li>
                  ))}
                </ul>
              </details>
            ))}
          </section>
        </div>
      )}
    </>
  );
}
