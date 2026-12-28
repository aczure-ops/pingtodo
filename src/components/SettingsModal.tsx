import { useEffect, useRef, useState } from "react";
import {
  Check,
  Clock,
  Copy,
  FolderGit2,
  Keyboard,
  Plug,
  Plus,
  QrCode,
  ShieldCheck,
  Trash2,
  Wand2,
  Wifi,
  X,
} from "lucide-react";
import { AgentConnectPanel } from "./AgentConnectPanel";
import { defaultGlobalShortcut, isMac } from "../utils/platform";
import type {
  AgentConnectionStatus,
  AgentKind,
  AppConfig,
  LanStatus,
} from "../types";

export type SettingsTab = "agents" | "general" | "lan";

interface SettingsModalProps {
  open: boolean;
  initialTab?: SettingsTab;
  config: AppConfig;
  lanStatus: LanStatus;
  agentConnectors: AgentConnectionStatus[];
  onSaveConfig: (next: AppConfig) => Promise<void>;
  onToggleLan: (enable: boolean) => Promise<LanStatus>;
  onRefreshAgents: () => Promise<AgentConnectionStatus[]>;
  onConnectAgent: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  onDisconnectAgent: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  onOpenOnboarding: () => void;
  onClose: () => void;
}

export function SettingsModal({
  open,
  initialTab = "general",
  config,
  lanStatus,
  agentConnectors,
  onSaveConfig,
  onToggleLan,
  onRefreshAgents,
  onConnectAgent,
  onDisconnectAgent,
  onOpenOnboarding,
  onClose,
}: SettingsModalProps) {
  const [tab, setTab] = useState<SettingsTab>(initialTab);
  const [draft, setDraft] = useState<AppConfig>(config);
  const [newRoot, setNewRoot] = useState("");
  const [saving, setSaving] = useState(false);
  const [savedToast, setSavedToast] = useState(false);
  const [lanBusy, setLanBusy] = useState(false);
  const [copiedUrl, setCopiedUrl] = useState(false);

  const wasOpenRef = useRef(false);

  useEffect(() => {
    if (open && !wasOpenRef.current) {
      setTab(initialTab);
      setDraft(config);
      void onRefreshAgents();
    }
    wasOpenRef.current = open;
  }, [open, initialTab, config, onRefreshAgents]);

  if (!open) return null;

  const handleAddRoot = () => {
    const trimmed = newRoot.trim();
    if (!trimmed || draft.scan_roots.includes(trimmed)) return;
    setDraft((prev) => ({
      ...prev,
      scan_roots: [...prev.scan_roots, trimmed],
    }));
    setNewRoot("");
  };

  const handleSave = async () => {
    setSaving(true);
    try {
      await onSaveConfig({
        ...draft,
        day_rollover_hour: Math.min(6, Math.max(0, draft.day_rollover_hour)),
      });
      setSavedToast(true);
      window.setTimeout(() => setSavedToast(false), 1400);
    } finally {
      setSaving(false);
    }
  };

  const handleToggleLanClick = async () => {
    setLanBusy(true);
    try {
      await onToggleLan(!lanStatus.enabled);
    } finally {
      setLanBusy(false);
    }
  };

  const handleCopyLanUrl = async () => {
    if (!lanStatus.url) return;
    try {
      await navigator.clipboard.writeText(lanStatus.url);
      setCopiedUrl(true);
      window.setTimeout(() => setCopiedUrl(false), 1400);
    } catch {
      // Ignore clipboard failure
    }
  };

  const padH = String(draft.day_rollover_hour).padStart(2, "0");

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-xs p-4"
      onClick={onClose}
      role="dialog"
      aria-modal="true"
      aria-label="PingTodo 设置"
    >
      <div
        onClick={(e) => e.stopPropagation()}
        style={{ height: "min(600px, calc(100vh - 48px))" }}
        className="flex w-full max-w-[740px] flex-col rounded-[14px] border border-[var(--mac-separator-strong)] bg-[var(--mac-canvas-bg)] shadow-2xl overflow-hidden"
      >
        {/* Header */}
        <div className="flex shrink-0 items-center justify-between border-b border-[var(--sc-border)] px-5 py-3.5">
          <div>
            <h2 className="text-sm font-semibold text-[var(--sc-text-primary)]">
              PingTodo 偏好设置
            </h2>
            <p className="text-[11px] text-[var(--sc-text-muted)]">
              本地配置真源：<span className="font-mono-code">~/.pingtodo/config.json</span> · 100% MIT 开源零遥测
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-md p-1 text-[var(--sc-text-muted)] hover:bg-[var(--sc-bg-hover)] hover:text-[var(--sc-text-primary)] cursor-pointer"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Body with Sidebar Tabs */}
        <div className="flex flex-1 min-h-0">
          <nav className="w-48 shrink-0 border-r border-[var(--sc-border)] bg-[var(--sc-bg-card)]/60 p-2.5 space-y-1">
            {[
              { id: "agents" as const, label: "连接 Agent 与无感 Todo", icon: Plug },
              { id: "general" as const, label: "通用与目录", icon: FolderGit2 },
              { id: "lan" as const, label: "手机看盘（同 Wi-Fi）", icon: Wifi },
            ].map((item) => {
              const Icon = item.icon;
              const active = tab === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => setTab(item.id)}
                  className={`w-full flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-[var(--sc-bg-hover)] text-[var(--sc-text-primary)]"
                      : "text-[var(--sc-text-muted)] hover:text-[var(--sc-text-primary)]"
                  }`}
                >
                  <Icon className="h-3.5 w-3.5" />
                  <span>{item.label}</span>
                </button>
              );
            })}

            <div className="pt-3 mt-3 border-t border-[var(--sc-border)]">
              <button
                type="button"
                onClick={() => {
                  onClose();
                  onOpenOnboarding();
                }}
                className="w-full flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs text-emerald-400 hover:bg-emerald-500/10 transition-colors cursor-pointer"
              >
                <Wand2 className="h-3.5 w-3.5" />
                <span>重新运行引导向导</span>
              </button>
            </div>
          </nav>

          {/* Tab Panel */}
          <div className="flex-1 min-h-0 overflow-y-auto sc-scroll p-5 space-y-5">
            {tab === "agents" && (
              <AgentConnectPanel
                connectors={agentConnectors}
                autoTodoMode={draft.auto_todo?.mode ?? "auto"}
                onChangeAutoTodoMode={async (mode) => {
                  const nextConfig: AppConfig = {
                    ...draft,
                    auto_todo: {
                      ...(draft.auto_todo ?? { merge_window_minutes: 45 }),
                      mode,
                    },
                  };
                  setDraft(nextConfig);
                  await onSaveConfig(nextConfig);
                }}
                onConnect={onConnectAgent}
                onDisconnect={onDisconnectAgent}
                onRefresh={onRefreshAgents}
              />
            )}

            {tab === "general" && (
              <>
                {/* Scan Roots */}
                <section className="space-y-2">
                  <label className="text-xs font-semibold text-[var(--sc-text-primary)]">
                    监控代码根目录（scan_roots）
                  </label>
                  <div className="flex items-center gap-1.5">
                    <input
                      type="text"
                      value={newRoot}
                      onChange={(e) => setNewRoot(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          handleAddRoot();
                        }
                      }}
                      placeholder="例如 ~/code 或 ~/projects"
                      className="flex-1 rounded-md border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1.5 font-mono-code text-xs text-[var(--sc-text-primary)] placeholder:text-[var(--sc-text-muted)] focus:border-emerald-500/50 focus:outline-none"
                    />
                    <button
                      type="button"
                      onClick={handleAddRoot}
                      className="inline-flex items-center gap-1 rounded-md border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1.5 text-xs text-[var(--sc-text-secondary)] hover:bg-[var(--sc-bg-hover)] cursor-pointer"
                    >
                      <Plus className="h-3.5 w-3.5" />
                      添加
                    </button>
                  </div>
                  <div className="space-y-1">
                    {draft.scan_roots.map((r) => (
                      <div
                        key={r}
                        className="flex items-center justify-between rounded-md border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1.5 font-mono-code text-xs text-[var(--sc-text-secondary)]"
                      >
                        <span className="truncate">{r}</span>
                        <button
                          type="button"
                          onClick={() =>
                            setDraft((prev) => ({
                              ...prev,
                              scan_roots: prev.scan_roots.filter((x) => x !== r),
                            }))
                          }
                          className="text-[var(--sc-text-muted)] hover:text-red-400 cursor-pointer"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ))}
                  </div>
                </section>

                {/* Notes Dir */}
                <section className="space-y-1.5">
                  <label className="text-xs font-semibold text-[var(--sc-text-primary)]">
                    Markdown 笔记目录（notes_dir）
                  </label>
                  <input
                    type="text"
                    value={draft.notes_dir ?? ""}
                    onChange={(e) =>
                      setDraft((prev) => ({
                        ...prev,
                        notes_dir: e.target.value,
                      }))
                    }
                    className="w-full rounded-md border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1.5 font-mono-code text-xs text-[var(--sc-text-primary)] focus:border-emerald-500/50 focus:outline-none"
                  />
                </section>

                {/* Logical Day Rollover Hour Slider (0..=6, default 4) */}
                <section className="space-y-2 rounded-lg border border-[var(--sc-border)] bg-[var(--sc-bg-card)] p-3.5">
                  <div className="flex items-center justify-between">
                    <label className="flex items-center gap-1.5 text-xs font-semibold text-[var(--sc-text-primary)]">
                      <Clock className="h-3.5 w-3.5 text-amber-400" />
                      逻辑自然日切日时间（day_rollover_hour）
                    </label>
                    <span className="rounded bg-amber-500/15 px-2 py-0.5 font-mono-code text-xs font-semibold text-amber-400 tabular-nums">
                      凌晨 {padH}:00
                    </span>
                  </div>
                  <input
                    type="range"
                    min={0}
                    max={6}
                    step={1}
                    value={draft.day_rollover_hour}
                    onChange={(e) =>
                      setDraft((prev) => ({
                        ...prev,
                        day_rollover_hour: Number(e.target.value),
                      }))
                    }
                    className="w-full accent-emerald-500 cursor-pointer"
                  />
                  <div className="flex justify-between font-mono-code text-[10px] text-[var(--sc-text-muted)] tabular-nums">
                    <span>00:00</span>
                    <span>01:00</span>
                    <span>02:00</span>
                    <span>03:00</span>
                    <span className="text-emerald-400 font-semibold">04:00 (默认)</span>
                    <span>05:00</span>
                    <span>06:00</span>
                  </div>
                  <p className="text-[11px] text-[var(--sc-text-muted)]">
                    {draft.day_rollover_hour === 0
                      ? "按传统午夜 00:00 切分自然日。"
                      : `当日 00:00–0${draft.day_rollover_hour - 1}:59 的熬夜提交与勾选仍归属前一日切片，Ship Log 统计窗口同步对齐 [${padH}:00, 次日 ${padH}:00)。`}
                  </p>
                </section>

                {/* Global Shortcut & Tray Mode */}
                <section className="grid grid-cols-2 gap-3">
                  <div className="space-y-1.5">
                    <label className="flex items-center gap-1.5 text-xs font-semibold text-[var(--sc-text-primary)]">
                      <Keyboard className="h-3.5 w-3.5 text-blue-400" />
                      全局呼出快捷键
                    </label>
                    <input
                      type="text"
                      value={draft.global_shortcut}
                      placeholder={defaultGlobalShortcut}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          global_shortcut: e.target.value,
                        }))
                      }
                      className="w-full rounded-md border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1.5 font-mono-code text-xs text-[var(--sc-text-primary)] focus:border-emerald-500/50 focus:outline-none"
                    />
                  </div>
                  <div className="flex items-center justify-between rounded-lg border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-3 py-2">
                    <div>
                      <div className="text-xs font-medium text-[var(--sc-text-primary)]">
                        {isMac ? "极简菜单栏图标" : "极简托盘图标"}
                      </div>
                      <div className="text-[10px] text-[var(--sc-text-muted)]">
                        {isMac
                          ? "仅显示红绿灯圆点，隐藏文字"
                          : "仅显示状态圆点（悬停查看详情）"}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={draft.tray_icon_only}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          tray_icon_only: e.target.checked,
                        }))
                      }
                      className="h-4 w-4 accent-emerald-500 cursor-pointer"
                    />
                  </div>
                </section>
              </>
            )}

            {tab === "lan" && (
              <section className="space-y-4">
                <div className="flex items-start justify-between gap-3 rounded-lg border border-[var(--sc-border)] bg-[var(--sc-bg-card)] p-4">
                  <div className="space-y-1">
                    <div className="flex items-center gap-2 text-xs font-semibold text-[var(--sc-text-primary)]">
                      <QrCode className="h-4 w-4 text-sky-400" />
                      手机同 Wi-Fi 实时看盘
                    </div>
                    <p className="text-[11px] text-[var(--sc-text-muted)] leading-relaxed">
                      不用装任何手机 App。开启后用 iPhone / iPad 相机扫码，即可在同一 Wi-Fi 下用浏览器实时查看今日待办和项目进度（只读防误触，关闭后立刻失效）。
                    </p>
                  </div>
                  <button
                    type="button"
                    disabled={lanBusy}
                    onClick={handleToggleLanClick}
                    className={`shrink-0 rounded-md px-3 py-1.5 text-xs font-semibold transition-colors cursor-pointer ${
                      lanStatus.enabled
                        ? "bg-red-500/15 text-red-400 border border-red-500/30 hover:bg-red-500/25"
                        : "bg-emerald-500 text-zinc-950 hover:bg-emerald-400"
                    }`}
                  >
                    {lanStatus.enabled ? "停止分享" : "生成扫码看盘"}
                  </button>
                </div>

                {lanStatus.enabled && lanStatus.url && (
                  <div className="rounded-lg border border-sky-500/30 bg-sky-500/[0.04] p-4 space-y-3">
                    <div className="flex items-center justify-between gap-2">
                      <span className="inline-flex items-center gap-1.5 text-xs font-semibold text-sky-400">
                        <ShieldCheck className="h-4 w-4" />
                        手机只读看板已开启 · 请用手机相机直接扫码
                      </span>
                      {lanStatus.expires_at && (
                        <span className="font-mono-code text-[10px] text-[var(--sc-text-muted)] tabular-nums shrink-0">
                          有效期至{" "}
                          {new Date(lanStatus.expires_at * 1000).toLocaleTimeString()}
                        </span>
                      )}
                    </div>

                    <div className="flex items-center gap-4">
                      <div className="flex h-36 w-36 shrink-0 items-center justify-center overflow-hidden rounded-[12px] border border-[var(--sc-border)] bg-white p-2.5 shadow-sm">
                        {lanStatus.qr_svg ? (
                          <div
                            className="h-full w-full [&>svg]:block [&>svg]:h-full [&>svg]:w-full"
                            dangerouslySetInnerHTML={{ __html: lanStatus.qr_svg }}
                          />
                        ) : (
                          <div className="flex flex-col items-center justify-center text-zinc-800 gap-1">
                            <QrCode className="h-14 w-14" />
                            <span className="text-[9px] font-mono-code">QR</span>
                          </div>
                        )}
                      </div>

                      <div className="min-w-0 flex-1 space-y-2.5">
                        <p className="text-[11px] text-[var(--sc-text-muted)] leading-relaxed">
                          {isMac
                            ? "确保手机和这台 Mac 连在同一个 Wi-Fi，扫码后直接打开浏览器即可，无需登录。"
                            : "确保手机和这台电脑连在同一个 Wi-Fi，扫码后直接打开浏览器即可，无需登录。"}
                        </p>
                        <div className="rounded border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1.5 font-mono-code text-[11px] text-[var(--sc-text-secondary)] break-all">
                          {lanStatus.url}
                        </div>
                        <button
                          type="button"
                          onClick={handleCopyLanUrl}
                          className="inline-flex items-center gap-1.5 rounded-md border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1 text-xs text-[var(--sc-text-primary)] hover:bg-[var(--sc-bg-hover)] cursor-pointer"
                        >
                          {copiedUrl ? (
                            <>
                              <Check className="h-3.5 w-3.5 text-emerald-400" />
                              <span className="text-emerald-400">已复制链接</span>
                            </>
                          ) : (
                            <>
                              <Copy className="h-3.5 w-3.5" />
                              <span>复制访问链接</span>
                            </>
                          )}
                        </button>
                      </div>
                    </div>
                  </div>
                )}
              </section>
            )}
          </div>
        </div>

        {/* Footer */}
        <div className="flex shrink-0 items-center justify-between border-t border-[var(--sc-border)] px-5 py-3 bg-[var(--sc-bg-card)]/60">
          <div className="text-[11px] text-emerald-400">
            {savedToast ? "✓ 配置已保存" : ""}
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-md border border-[var(--sc-border)] px-3 py-1.5 text-xs text-[var(--sc-text-secondary)] hover:bg-[var(--sc-bg-hover)] cursor-pointer"
            >
              关闭
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={handleSave}
              className="rounded-md bg-emerald-500 px-4 py-1.5 text-xs font-semibold text-zinc-950 hover:bg-emerald-400 disabled:opacity-40 cursor-pointer"
            >
              {saving ? "保存中…" : "保存配置"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
