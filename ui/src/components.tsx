import { Check, LoaderCircle, Search, X, type LucideIcon } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import type { Tone } from "./format";

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "danger" | "plain" | "ghost";
  icon?: LucideIcon;
  busy?: boolean;
};

export function Button({ variant = "plain", icon: Icon, busy, disabled, children, ...rest }: ButtonProps) {
  return (
    <button type="button" className={`btn ${variant}`} disabled={disabled || busy} {...rest}>
      {busy ? <Spinner /> : Icon && <Icon size={16} aria-hidden />}
      {children}
    </button>
  );
}

export function IconButton({ icon: Icon, label, ...rest }: { icon: LucideIcon; label: string } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button type="button" className="icon-btn" aria-label={label} title={label} {...rest}>
      <Icon size={16} aria-hidden />
    </button>
  );
}

export const Spinner = () => <LoaderCircle size={16} className="spin" aria-hidden />;

export const Tag = ({ tone, children }: { tone: Tone; children: ReactNode }) => (
  <span className={`tag ${tone}`}>{children}</span>
);

/** Screen title and actions. Also the window's drag handle, as there is no title bar. */
export function Header({ title, sub, children }: { title: string; sub?: ReactNode; children?: ReactNode }) {
  return (
    <header className="page-head" data-tauri-drag-region>
      <div className="page-title" data-tauri-drag-region>
        <h1 data-tauri-drag-region>{title}</h1>
        {sub && <p data-tauri-drag-region>{sub}</p>}
      </div>
      <div className="actions">{children}</div>
    </header>
  );
}

export function Empty({ icon: Icon, title, children }: { icon: LucideIcon; title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <Icon size={32} strokeWidth={1.5} aria-hidden />
      <h2>{title}</h2>
      {children}
    </div>
  );
}

export function Checkbox({ checked, onChange, label, disabled }: {
  checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean;
}) {
  return (
    <span className="check" onClick={(e) => e.stopPropagation()}>
      <input type="checkbox" checked={checked} disabled={disabled} aria-label={label}
        onChange={(e) => onChange(e.target.checked)} />
      <Check size={12} strokeWidth={3.5} aria-hidden />
    </span>
  );
}

/** A checkbox with its text, for dialogs. */
export function CheckRow({ checked, onChange, children }: {
  checked: boolean; onChange: (v: boolean) => void; children: ReactNode;
}) {
  return (
    <label className="check-row">
      <span className="check">
        <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} />
        <Check size={12} strokeWidth={3.5} aria-hidden />
      </span>
      <span>{children}</span>
    </label>
  );
}

export function SearchField({ value, onChange, placeholder }: {
  value: string; onChange: (v: string) => void; placeholder: string;
}) {
  return (
    <label className="search">
      <Search size={15} aria-hidden />
      <input type="search" value={value} placeholder={placeholder} aria-label={placeholder} spellCheck={false}
        onChange={(e) => onChange(e.target.value)} />
    </label>
  );
}

export function Segmented<V extends string>({ value, options, onChange, label }: {
  value: V; options: [V, string][]; onChange: (v: V) => void; label: string;
}) {
  return (
    <div className="segmented" role="group" aria-label={label}>
      {options.map(([v, text]) => (
        <button key={v} type="button" aria-pressed={v === value} onClick={() => onChange(v)}>{text}</button>
      ))}
    </div>
  );
}

export function Select<V extends string>({ value, options, onChange, label }: {
  value: V; options: [V, string][]; onChange: (v: V) => void; label: string;
}) {
  return (
    <select className="select" value={value} aria-label={label} onChange={(e) => onChange(e.target.value as V)}>
      {options.map(([v, text]) => <option key={v} value={v}>{text}</option>)}
    </select>
  );
}

/** Details of one item, in the place of the chart until closed. */
export function Detail({ label, closeLabel, onClose, children }: {
  label: string; closeLabel: string; onClose: () => void; children: ReactNode;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector("dialog[open]")) onClose();
    };
    addEventListener("keydown", onKey);
    return () => removeEventListener("keydown", onKey);
  });
  return (
    <aside className="inspector" aria-label={label}>
      <IconButton icon={X} label={closeLabel} onClick={onClose} />
      {children}
    </aside>
  );
}

/** Native modal: keeps focus inside and closes with Esc. */
export function Modal({ title, onClose, children, actions }: {
  title: string; onClose: () => void; children: ReactNode; actions: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close(); // gives the focus back to where it was
  }, []);
  return (
    <dialog ref={ref} className="modal" aria-label={title} onCancel={(e) => { e.preventDefault(); onClose(); }}>
      <h2>{title}</h2>
      <div className="modal-body">{children}</div>
      <div className="modal-actions">{actions}</div>
    </dialog>
  );
}
