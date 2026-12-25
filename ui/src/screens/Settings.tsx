import { Download, FolderOpen, Plus, ShieldCheck, X } from "lucide-react";
import { useEffect, useId, useState, type ReactNode } from "react";
import { call } from "../api";
import { Button, Header, IconButton, Segmented } from "../components";
import { get, run, set, toast, updateConfig, useStore, useT } from "../store";
import type { Backend, BuiltinTarget, Config } from "../types";

export function SettingsScreen() {
  const t = useT();
  const tab = useStore((s) => s.settingsTab);
  const config = useStore((s) => s.config);
  const Tab = { general: General, ai: Ai, targets: Targets, safety: Safety }[tab];
  return (
    <>
      <Header title={t("Cài đặt", "Settings")} sub={t("Thay đổi được lưu ngay", "Changes are saved right away")}>
        <Segmented label={t("Nhóm cài đặt", "Settings group")} value={tab} onChange={(v) => set({ settingsTab: v })}
          options={[["general", t("Chung", "General")], ["targets", t("Mục quét", "Scan targets")],
            ["safety", t("An toàn", "Safety")], ["ai", "AI"]]} />
      </Header>
      <div className="body scroll page cards"><Tab config={config} /></div>
    </>
  );
}

function Card({ title, note, children }: { title: string; note?: string; children: ReactNode }) {
  return <section className="card rows"><h2>{title}</h2>{note && <p className="note">{note}</p>}{children}</section>;
}

function Switch({ title, text, checked, onChange }: {
  title: string; text?: string; checked: boolean; onChange: (v: boolean) => void;
}) {
  return (
    <label className="setting">
      <div><b>{title}</b>{text && <p>{text}</p>}</div>
      <input type="checkbox" role="switch" className="switch" checked={checked} onChange={(e) => onChange(e.target.checked)} />
    </label>
  );
}

function Slider({ title, value, min, max, step = 1, show, onChange }: {
  title: string; value: number; min: number; max: number; step?: number; show: string; onChange: (v: number) => void;
}) {
  const id = useId();
  return (
    <div className="setting">
      <label htmlFor={id}><b>{title}</b></label>
      <span className="slider">
        <input id={id} type="range" min={min} max={max} step={step} value={value} aria-valuetext={show}
          onChange={(e) => onChange(Number(e.target.value))} />
        <output htmlFor={id}>{show}</output>
      </span>
    </div>
  );
}

function Radio({ name, title, text, checked, onSelect }: {
  name: string; title: string; text: string; checked: boolean; onSelect: () => void;
}) {
  return (
    <label className="setting radio">
      <input type="radio" name={name} checked={checked} onChange={onSelect} />
      <div><b>{title}</b><p>{text}</p></div>
    </label>
  );
}

type TabProps = { config: Config };

function General({ config: c }: TabProps) {
  const t = useT();
  const agent = useStore((s) => s.status.launch_agent);
  const days = (n: number) => t(`${n} ngày`, n === 1 ? "1 day" : `${n} days`);
  return <>
    <Card title={t("Giao diện", "Appearance")}>
      <div className="setting"><b>{t("Màu nền", "Theme")}</b>
        <Segmented label={t("Màu nền", "Theme")} value={c.theme} onChange={(theme) => updateConfig({ theme })}
          options={[["Dark", t("Tối", "Dark")], ["Light", t("Sáng", "Light")]]} /></div>
      <div className="setting"><b>{t("Ngôn ngữ", "Language")}</b>
        <Segmented label={t("Ngôn ngữ", "Language")} value={c.language} onChange={(language) => updateConfig({ language })}
          options={[["Vietnamese", "Tiếng Việt"], ["English", "English"]]} /></div>
    </Card>
    <Card title={t("Quét", "Scanning")}>
      <Switch title={t("Quét khi mở app", "Scan when the app opens")} checked={c.auto_scan_on_startup}
        onChange={(auto_scan_on_startup) => updateConfig({ auto_scan_on_startup })} />
      <Slider title={t("Coi là lâu chưa dùng sau", "Mark as stale after")} min={3} max={180} value={c.stale_days_threshold}
        show={days(c.stale_days_threshold)} onChange={(stale_days_threshold) => updateConfig({ stale_days_threshold })} />
    </Card>
    <Card title={t("Nhắc dọn định kỳ", "Cleanup reminders")}
      note={t("macOS chạy một lần quét chỉ đọc ở nền rồi gửi thông báo. Không tự xóa gì.", "macOS runs a read-only scan in the background and notifies you. It never deletes anything.")}>
      <Switch title={t("Bật nhắc dọn", "Remind me")} checked={agent} onChange={(enabled) => run("set_launch_agent", { enabled })} />
      <Slider title={t("Kiểm tra mỗi", "Check every")} min={1} max={30} value={c.reminder_interval_days}
        show={days(c.reminder_interval_days)} onChange={(reminder_interval_days) => updateConfig({ reminder_interval_days })} />
      <Slider title={t("Chỉ nhắc khi dọn được hơn", "Only when it can free more than")} min={1} max={100} value={c.notify_threshold_gb}
        show={`${c.notify_threshold_gb} GB`} onChange={(notify_threshold_gb) => updateConfig({ notify_threshold_gb })} />
      {agent && <p className="note">{t("Đổi chu kỳ thì tắt rồi bật lại nhắc dọn để áp dụng.", "After changing the interval, turn reminders off and on again to apply it.")}</p>}
    </Card>
    <Updates config={c} />
  </>;
}

function Updates({ config: c }: TabProps) {
  const t = useT();
  const { version, update } = useStore((s) => s.status);
  const [checking, setChecking] = useState(false);
  const check = async () => {
    setChecking(true);
    try {
      if (!(await call<string | null>("check_update"))) toast(t("Bạn đang dùng bản mới nhất", "You have the latest version"));
    } catch (e) {
      toast(t(`Không kiểm tra được bản mới: ${e}`, `Could not check for updates: ${e}`), true);
    }
    setChecking(false);
  };
  return (
    <Card title={t("Phiên bản", "Version")}>
      <div className="setting">
        <div><b>MacSweep AI {version}</b>
          {update && <p>{t(`Có bản mới ${update}. Tải file dmg rồi kéo app vào Applications.`, `Version ${update} is out. Download the dmg and drag the app to Applications.`)}</p>}</div>
        {update
          ? <Button variant="primary" icon={Download} onClick={() => run("open_release_page")}>{t("Mở trang tải về", "Open download page")}</Button>
          : <Button busy={checking} onClick={check}>{t("Kiểm tra bản mới", "Check for updates")}</Button>}
      </div>
      <Switch title={t("Kiểm tra bản mới khi mở app", "Check for updates when the app opens")}
        text={t("Chỉ hỏi GitHub số phiên bản mới nhất, không gửi dữ liệu của bạn.", "Only asks GitHub for the latest version number. None of your data is sent.")}
        checked={c.check_updates_on_startup} onChange={(check_updates_on_startup) => updateConfig({ check_updates_on_startup })} />
    </Card>
  );
}

function Targets({ config: c }: TabProps) {
  const t = useT();
  const [targets, setTargets] = useState<BuiltinTarget[]>([]);
  useEffect(() => { call<BuiltinTarget[]>("builtin_targets").then(setTargets); }, []);
  return <>
    <Card title={t("Thư mục chứa dự án", "Project folders")}
      note={t("Tìm target/ và node_modules/ trong các thư mục này.", "Looks for target/ and node_modules/ in these folders.")}>
      <PathList paths={c.project_scan_roots} onChange={(project_scan_roots) => updateConfig({ project_scan_roots })} />
    </Card>
    <Card title={t("Không bao giờ xóa", "Never delete")}
      note={t("MacSweep bỏ qua các đường dẫn này và mọi thứ bên trong.", "MacSweep leaves these paths and everything in them alone.")}>
      <PathList paths={c.excluded_paths} onChange={(excluded_paths) => updateConfig({ excluded_paths })} />
    </Card>
    <Card title={t("Mục dọn riêng của bạn", "Your own cleanup targets")}>
      {c.custom_targets.map((ct) => (
        <div className="setting" key={ct.id}>
          <div><b>{ct.name}</b><p className="path">{ct.path}</p></div>
          <span className="row">
            <input type="checkbox" role="switch" className="switch" checked={ct.enabled} aria-label={ct.name}
              onChange={(e) => updateConfig({ custom_targets: c.custom_targets.map((x) => x === ct ? { ...x, enabled: e.target.checked } : x) })} />
            <IconButton icon={X} label={t(`Bỏ ${ct.name}`, `Remove ${ct.name}`)}
              onClick={() => updateConfig({ custom_targets: c.custom_targets.filter((x) => x !== ct) })} />
          </span>
        </div>
      ))}
      <AddTarget />
    </Card>
    <Card title={t("Mục quét có sẵn", "Built-in targets")}>
      {targets.map((m) => (
        <Switch key={m.id} title={m.name} text={m.path_hint} checked={c.builtin_target_enabled[m.id] ?? true}
          onChange={(on) => updateConfig({ builtin_target_enabled: { ...get().config.builtin_target_enabled, [m.id]: on } })} />
      ))}
    </Card>
  </>;
}

function PathInput({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const t = useT();
  return <>
    <input className="input grow" value={value} spellCheck={false} aria-label={t("Đường dẫn", "Path")} placeholder="~/Projects"
      onChange={(e) => onChange(e.target.value)} />
    <Button icon={FolderOpen} onClick={async () => {
      const picked = await call<string | null>("pick_folder");
      if (picked) onChange(picked);
    }}>{t("Chọn", "Choose")}</Button>
  </>;
}

function PathList({ paths, onChange }: { paths: string[]; onChange: (paths: string[]) => void }) {
  const t = useT();
  const [draft, setDraft] = useState("");
  const path = draft.trim();
  return <>
    {paths.map((p) => (
      <div className="setting" key={p}><span className="path">{p}</span>
        <IconButton icon={X} label={t(`Bỏ ${p}`, `Remove ${p}`)} onClick={() => onChange(paths.filter((x) => x !== p))} /></div>
    ))}
    <form className="field-row" onSubmit={(e) => {
      e.preventDefault();
      if (!paths.includes(path)) onChange([...paths, path]);
      setDraft("");
    }}>
      <PathInput value={draft} onChange={setDraft} />
      <Button type="submit" icon={Plus} disabled={!path}>{t("Thêm", "Add")}</Button>
    </form>
  </>;
}

function AddTarget() {
  const t = useT();
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  return (
    <form className="field-row" onSubmit={(e) => {
      e.preventDefault();
      const target = { id: `c${Date.now()}`, name: name.trim(), path: path.trim(), category: "Custom", safe_by_default: false, enabled: true };
      updateConfig({ custom_targets: [...get().config.custom_targets, target] });
      setName("");
      setPath("");
    }}>
      <input className="input" value={name} onChange={(e) => setName(e.target.value)} aria-label={t("Tên mục", "Name")}
        placeholder={t("Tên mục", "Name")} />
      <PathInput value={path} onChange={setPath} />
      <Button type="submit" icon={Plus} disabled={!name.trim() || !path.trim()}>{t("Thêm", "Add")}</Button>
    </form>
  );
}

function Safety({ config: c }: TabProps) {
  const t = useT();
  return <>
    <Card title={t("Khi dọn", "When cleaning")}>
      <Radio name="mode" title={t("Đưa vào Thùng rác", "Move to Trash")} checked={c.delete_mode === "MoveToTrash"}
        text={t("Lấy lại được nếu xóa nhầm. Dung lượng chỉ trống khi bạn đổ Thùng rác.", "You can get things back. Space is freed once you empty the Trash.")}
        onSelect={() => updateConfig({ delete_mode: "MoveToTrash" })} />
      <Radio name="mode" title={t("Xóa vĩnh viễn", "Delete permanently")} checked={c.delete_mode === "PermanentDelete"}
        text={t("Trống dung lượng ngay, không lấy lại được.", "Frees space right away. There is no undo.")}
        onSelect={() => updateConfig({ delete_mode: "PermanentDelete" })} />
      <Switch title={t("Hỏi lại trước khi dọn", "Ask before cleaning")} checked={c.confirm_before_delete}
        onChange={(confirm_before_delete) => updateConfig({ confirm_before_delete })} />
      <Switch title={t("Bảo vệ thư mục đang dùng", "Protect folders in use")}
        text={t("Không dọn mục có tiến trình đang chạy bên trong.", "Skips items that a running process is using.")}
        checked={c.protect_active_processes} onChange={(protect_active_processes) => updateConfig({ protect_active_processes })} />
    </Card>
    <section className="callout safe">
      <ShieldCheck size={20} aria-hidden />
      <div><b>{t("Luôn được bảo vệ, không tắt được", "Always protected, cannot be turned off")}</b>
        <p>{t("Thư mục hệ thống, Desktop, Documents, Downloads, Pictures, Keychain, SSH, GnuPG, AWS, Kubernetes và các file khóa, kể cả khi truy cập qua liên kết. AI chỉ đưa ra đánh giá, không tự xóa.",
              "System folders, Desktop, Documents, Downloads, Pictures, Keychain, SSH, GnuPG, AWS, Kubernetes and key files, even through links. The AI only gives opinions and never deletes.")}</p></div>
    </section>
  </>;
}

function Ai({ config: c }: TabProps) {
  const t = useT();
  const learned = useStore((s) => s.status.feedback_count);
  const [testing, setTesting] = useState(false);
  const ai = (patch: Partial<Config["ai"]>) => updateConfig({ ai: { ...get().config.ai, ...patch } });
  const test = async () => {
    setTesting(true);
    try {
      toast(await call<string>("test_backend", { backend: c.ai.backend }));
    } catch (e) {
      toast(String(e), true);
    }
    setTesting(false);
  };
  const engines: [Backend, string, string][] = [
    ["OnDeviceMl", t("Mô hình trên máy", "On-device model"), t("Khuyên dùng. Tức thì, không cần mạng, học theo phản hồi của bạn.", "Recommended. Instant, offline, learns from your answers.")],
    ["LocalHttpApi", "Local API", t("Ollama, LM Studio hoặc llama-server.", "Ollama, LM Studio or llama-server.")],
    ["ClaudeCodeCli", "Claude CLI", t("Gọi lệnh claude ở chế độ chỉ đọc. Tên và đường dẫn các mục được gửi đi.", "Calls claude read-only. Item names and paths are sent to it.")],
    ["AgyCli", "AGY CLI", t("Gọi lệnh agy ở chế độ chỉ đọc. Tên và đường dẫn các mục được gửi đi.", "Calls agy read-only. Item names and paths are sent to it.")],
  ];
  const field = (label: string, key: "api_base_url" | "api_model" | "api_key" | "claude_cli_path" | "claude_model" | "agy_cli_path" | "agy_model", hint = "") => (
    <label className="setting" key={key}><b>{label}</b>
      <input className="input wide" type={key === "api_key" ? "password" : "text"} value={c.ai[key]} placeholder={hint}
        spellCheck={false} onChange={(e) => ai({ [key]: e.target.value })} /></label>
  );
  const optional = t("Mặc định", "Default");
  return <>
    <Card title={t("Cách phân loại", "Engine")}>
      {engines.map(([id, title, text]) => (
        <Radio key={id} name="engine" title={title} text={text} checked={c.ai.backend === id} onSelect={() => ai({ backend: id })} />
      ))}
    </Card>
    {c.ai.backend !== "OnDeviceMl" && (
      <Card title={t("Kết nối", "Connection")}>
        {c.ai.backend === "LocalHttpApi" && [field(t("Địa chỉ", "Base URL"), "api_base_url"), field("Model", "api_model"),
          field("API key", "api_key", t("Không bắt buộc", "Optional"))]}
        {c.ai.backend === "ClaudeCodeCli" && [field(t("Đường dẫn", "Path"), "claude_cli_path"), field("Model", "claude_model", optional)]}
        {c.ai.backend === "AgyCli" && [field(t("Đường dẫn", "Path"), "agy_cli_path"), field("Model", "agy_model", optional)]}
        <div className="field-row"><Button busy={testing} onClick={test}>{t("Kiểm tra kết nối", "Test connection")}</Button></div>
      </Card>
    )}
    <Card title={t("Mô hình trên máy", "On-device model")}>
      <Slider title={t("Chỉ gọi là rác khi chắc từ", "Call it junk only when at least")} min={0.5} max={0.95} step={0.05}
        value={c.ai.junk_confidence_threshold} show={`${Math.round(c.ai.junk_confidence_threshold * 100)}%`}
        onChange={(junk_confidence_threshold) => ai({ junk_confidence_threshold })} />
      <Switch title={t("Học theo phản hồi của tôi", "Learn from my answers")} checked={c.ai.enable_online_learning}
        onChange={(enable_online_learning) => ai({ enable_online_learning })} />
      <div className="setting"><div><b>{t("Dữ liệu đã học", "Learned data")}</b><p>{t(`${learned} phản hồi`, `${learned} answers`)}</p></div>
        <Button disabled={!learned} onClick={() => run("reset_feedback")}>{t("Xóa dữ liệu đã học", "Forget answers")}</Button></div>
    </Card>
  </>;
}
