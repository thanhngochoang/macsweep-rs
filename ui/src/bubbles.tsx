import { useLayoutEffect, useMemo, useRef, useState, type MouseEvent, type ReactNode } from "react";
import { bytes, count } from "./format";
import { packBubbles, type Bubble } from "./logic";
import { useT } from "./store";

export type BubbleTone = "teal" | "violet" | "green" | "amber" | "red";
export interface BubbleItem { id: string; name: string; size_bytes: number; tone: BubbleTone; art?: (size: number) => ReactNode }

/**
 * A list as circles, with the area as the size. It only repeats a list shown beside it, which is
 * what the keyboard and screen readers use.
 */
export function BubbleChart({ items, legend = [], hot, picked, onHover, onClick, onMenu }: {
  items: BubbleItem[];
  legend?: [BubbleTone, string][];
  /** The item under the pointer, lit up in the list and in the chart. */
  hot: string | null;
  picked?: (id: string) => boolean;
  onHover: (id: string | null) => void;
  onClick: (id: string, e: MouseEvent) => void;
  onMenu?: (id: string, e: MouseEvent) => void;
}) {
  const t = useT();
  const ref = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ width: 0, height: 0 });
  useLayoutEffect(() => {
    const read = () => setBox({ width: ref.current!.clientWidth, height: ref.current!.clientHeight });
    read();
    const observer = new ResizeObserver(read);
    observer.observe(ref.current!);
    return () => observer.disconnect();
  }, []);
  const { bubbles, rest } = useMemo(() => packBubbles(items, box.width, box.height), [items, box]);
  const byId = useMemo(() => new Map(items.map((i) => [i.id, i])), [items]);
  const tones = new Set(bubbles.map((b) => b.id !== null && byId.get(b.id)?.tone));

  const draw = ({ id, x, y, r, size_bytes }: Bubble, i: number) => {
    const item = id === null ? undefined : byId.get(id);
    const name = item?.name ?? t(`${count(rest.count)} mục nhỏ`, `${count(rest.count)} small items`);
    const state = ["bubble", item?.tone ?? "rest", item && hot === id && "hot", item && picked?.(item.id) && "picked"];
    return (
      <button key={id === null ? "rest" : `=${id}`} type="button" tabIndex={-1} disabled={!item} title={`${name}, ${bytes(size_bytes)}`}
        className={state.filter(Boolean).join(" ")}
        style={{
          left: x - r, top: y - r, width: 2 * r, height: 2 * r,
          fontSize: Math.max(11, Math.min(19, r / 6)), animationDelay: `${Math.min(i, 10) * 18}ms`,
        }}
        onMouseEnter={() => onHover(id)} onMouseLeave={() => onHover(null)}
        onClick={(e) => item && onClick(item.id, e)} onContextMenu={(e) => item && onMenu?.(item.id, e)}>
        {r > 72 && item?.art?.(r * 0.55)}
        {r > 27 && <span>{name}</span>}
        {r > 36 && <b>{bytes(size_bytes)}</b>}
      </button>
    );
  };
  return (
    <section className="chart" aria-hidden>
      <div className="bubbles" ref={ref}>{bubbles.map(draw)}</div>
      <p className="legend">
        {legend.filter(([tone]) => tones.has(tone)).map(([tone, text]) => <span key={tone}><i className={tone} />{text}</span>)}
        {rest.size_bytes > 0 && <span><i className="rest" />{t("Các mục nhỏ gộp lại", "Small items together")}</span>}
      </p>
    </section>
  );
}
