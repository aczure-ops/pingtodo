import { useEffect, useState } from "react";
import {
  ArrowRight,
  Check,
  CheckCircle2,
  FolderGit2,
  Loader2,
  Plus,
  RefreshCw,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { AgentConnectPanel } from "./AgentConnectPanel";
import { isMac } from "../utils/platform";
import type {
  AgentConnectionStatus,
  AgentKind,
  AppConfig,
  EnvSelfCheckReport,
  LocalPathDiscovery,
} from "../types";

const FALLBACK_PRESET_ROOTS = ["~/code", "~/projects", "~/workspace", "~/dev"];

interface OnboardingWizardProps {
  open: boolean;
  config: AppConfig;
  envReport: EnvSelfCheckReport | null;
  agentConnectors: AgentConnectionStatus[];
  onUpdateConfig: (next: AppConfig) => Promise<void>;
  onRunEnvSelfCheck: () => Promise<EnvSelfCheckReport>;
  onDiscoverLocalPaths: () => Promise<LocalPathDiscovery>;
  onRefreshAgents: () => Promise<AgentConnectionStatus[]>;
  onConnectAgent: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  onDisconnectAgent: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  onClose: () => void;
}

export function OnboardingWizard({
  open,
  config,
  envReport,
  agentConnectors,
  onUpdateConfig,
  onRunEnvSelfCheck,
  onDiscoverLocalPaths,
  onRefreshAgents,
  onConnectAgent,
  onDisconnectAgent,
  onClose,
}: OnboardingWizardProps) {
  const [step, setStep] = useState<1 | 2 | 3>(1);
  const [roots, setRoots] = useState<string[]>(config.scan_roots);
  const [customRoot, setCustomRoot] = useState("");
  const [notesDir, setNotesDir] = useState(
    config.notes_dir ?? "~/Documents/PingTodoNotes",
  );
  const [checkingEnv, setCheckingEnv] = useState(false);
  const [discoveringPaths, setDiscoveringPaths] = useState(false);
  const [discovery, setDiscovery] = useState<LocalPathDiscovery | null>(null);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setDiscoveringPaths(true);
    onDiscoverLocalPaths()
      .then((res) => {
        if (cancelled) return;
        setDiscovery(res);
        if (
          config.scan_roots.length === 0 &&
          res.suggested_roots.length > 0
        ) {
          setRoots((prev) =>
            prev.length === 0 ? [res.suggested_roots[0].path] : prev,
          );
        }
        if (!config.notes_dir && res.suggested_notes_dirs.length > 0) {
          setNotesDir(res.suggested_notes_dirs[0]);
        }
      })
      .finally(() => {
        if (!cancelled) setDiscoveringPaths(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, config.scan_roots.length, config.notes_dir, onDiscoverLocalPaths]);

  useEffect(() => {
    if (open && step === 2 && !envReport) {
      setCheckingEnv(true);
      onRunEnvSelfCheck().finally(() => setCheckingEnv(false));
    }
    if (open && step === 3) {
      void onRefreshAgents();
    }
    // Only trigger on step/open transitions
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, step]);

  if (!open) return null;

  const togglePreset = (dir: string) => {
    setRoots((prev) =>
      prev.includes(dir) ? prev.filter((r) => r !== dir) : [...prev, dir],
    );
  };

  const addCustomRoot = () => {
    const trimmed = customRoot.trim();
    if (!trimmed || roots.includes(trimmed)) return;
    setRoots((prev) => [...prev, trimmed]);
    setCustomRoot("");
  };

  const handleSaveStep1 = async () => {
    await onUpdateConfig({
      ...config,
      scan_roots: roots,
      notes_dir: notesDir.trim() || "~/Documents/PingTodoNotes",
    });
    setStep(2);
  };

  const handleReCheck = async () => {
    setCheckingEnv(true);
    try {
      await onRunEnvSelfCheck();
    } finally {
      setCheckingEnv(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 backdrop-blur-[2px] p-4"
      role="dialog"
      aria-modal="true"
      aria-label="PingTodo 首次启动向导"
    >
      {/* Strictly viewport-bounded flex column: Header + Stepper + Scrollable Body + Sticky Footer */}
      <div
        style={{
          backgroundColor: "var(--mac-canvas-bg)",
          borderColor: "var(--mac-separator-strong)",
          color: "var(--mac-label)",
        }}
        className="flex max-h-[calc(100vh-32px)] w-full max-w-[680px] flex-col rounded-[12px] border shadow-2xl overflow-hidden"
      >
        {/* Header (pinned) */}
        <div
          style={{
            backgroundColor: "var(--mac-toolbar-bg)",
            borderColor: "var(--mac-separator)",
          }}
          className="flex items-center justify-between border-b px-5 py-3.5 shrink-0"
        >
          <div className="flex items-center gap-2.5">
            <span
              className="h-2.5 w-2.5 rounded-full"
              style={{ backgroundColor: "var(--mac-green)" }}
            />
            <div>
              <h2 className="text-[14px] font-semibold">欢迎使用 PingTodo</h2>
              <p
                className="text-[11.5px]"
                style={{ color: "var(--mac-secondary)" }}
              >
                3 步完成项目监控、本地 Markdown 挂载与一键授权 AI Agent
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-[6px] p-1 text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] cursor-pointer"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Step Indicator (pinned & clickable to jump freely) */}
        <div
          style={{
            backgroundColor: "var(--mac-sidebar-bg)",
            borderColor: "var(--mac-separator)",
          }}
          className="grid grid-cols-3 border-b text-[11.5px] shrink-0"
        >
          {[
            { n: 1 as const, label: "1. 选择项目与笔记目录" },
            { n: 2 as const, label: "2. 本机环境检测" },
            { n: 3 as const, label: "3. 一键授权 AI Agent" },
          ].map((s) => (
            <button
              key={s.n}
              type="button"
              onClick={() => setStep(s.n)}
              style={{
                borderBottomColor:
                  step === s.n
                    ? "var(--mac-accent)"
                    : step > s.n
                      ? "var(--mac-green)"
                      : "transparent",
                color:
                  step === s.n
                    ? "var(--mac-label)"
                    : step > s.n
                      ? "var(--mac-green)"
                      : "var(--mac-secondary)",
              }}
              className="px-3 py-2.5 text-center font-medium border-b-2 transition-colors cursor-pointer hover:text-[var(--mac-label)]"
            >
              {s.label}
            </button>
          ))}
        </div>

        {/* Scrollable Step Body — NEVER clipped at any window height */}
        <div className="flex-1 min-h-0 overflow-y-auto sc-scroll p-5 space-y-4">
          {step === 1 && (
            <>
              <div className="space-y-2">
                <label className="flex items-center gap-1.5 text-[12.5px] font-semibold">
                  <FolderGit2
                    className="h-3.5 w-3.5"
                    style={{ color: "var(--mac-accent)" }}
                  />
                  代码根目录（自动扫描所有仓库及隐藏工作树）
                </label>
                <div className="space-y-2">
                  {discoveringPaths && !discovery ? (
                    <div
                      className="flex items-center gap-1.5 text-[11.5px]"
                      style={{ color: "var(--mac-secondary)" }}
                    >
                      <Loader2 className="h-3 w-3 animate-spin" />
                      <span>正在探测本机真实 Git 仓库目录…</span>
                    </div>
                  ) : discovery && discovery.suggested_roots.length > 0 ? (
                    <div className="space-y-1.5">
                      <div
                        className="flex items-center gap-1 text-[11px] font-medium"
                        style={{ color: "var(--mac-green)" }}
                      >
                        <Sparkles className="h-3 w-3" />
                        <span>已自动探测到本机真实代码目录</span>
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {discovery.suggested_roots.map((item) => {
                          const active = roots.includes(item.path);
                          return (
                            <button
                              key={item.path}
                              type="button"
                              onClick={() => togglePreset(item.path)}
                              style={
                                active
                                  ? {
                                      backgroundColor: "var(--mac-accent-soft)",
                                      borderColor: "var(--mac-accent)",
                                      color: "var(--mac-accent)",
                                    }
                                  : {
                                      backgroundColor: "var(--mac-card-bg)",
                                      borderColor:
                                        "var(--mac-separator-strong)",
                                      color: "var(--mac-label)",
                                    }
                              }
                              className="inline-flex items-center gap-1.5 rounded-[6px] border px-2.5 py-1 font-mono-code text-[12px] font-medium transition-colors cursor-pointer"
                            >
                              {active && <Check className="h-3 w-3" />}
                              <span>{item.path}</span>
                              <span
                                style={{
                                  backgroundColor: active
                                    ? "rgba(0, 122, 255, 0.14)"
                                    : "var(--mac-control-bg)",
                                  color: active
                                    ? "var(--mac-accent)"
                                    : "var(--mac-secondary)",
                                }}
                                className="rounded px-1 py-[0.5px] font-sans text-[10px] tabular-nums"
                              >
                                {item.repo_count} 仓
                              </span>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  ) : (
                    <div className="flex flex-wrap gap-1.5">
                      {FALLBACK_PRESET_ROOTS.map((dir) => {
                        const active = roots.includes(dir);
                        return (
                          <button
                            key={dir}
                            type="button"
                            onClick={() => togglePreset(dir)}
                            style={
                              active
                                ? {
                                    backgroundColor: "var(--mac-accent-soft)",
                                    borderColor: "var(--mac-accent)",
                                    color: "var(--mac-accent)",
                                  }
                                : {
                                    backgroundColor: "var(--mac-card-bg)",
                                    borderColor: "var(--mac-separator-strong)",
                                    color: "var(--mac-secondary)",
                                  }
                            }
                            className="inline-flex items-center gap-1 rounded-[6px] border px-2.5 py-1 font-mono-code text-[12px] font-medium transition-colors cursor-pointer"
                          >
                            {active && <Check className="h-3 w-3" />}
                            {dir}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>

                <div className="flex items-center gap-2 pt-1">
                  <input
                    type="text"
                    value={customRoot}
                    onChange={(e) => setCustomRoot(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addCustomRoot();
                      }
                    }}
                    placeholder="添加自定义目录路径，例如 ~/work/my-projects"
                    style={{
                      backgroundColor: "var(--mac-sidebar-bg)",
                      borderColor: "var(--mac-separator-strong)",
                      color: "var(--mac-label)",
                    }}
                    className="flex-1 rounded-[7px] border px-3 py-1.5 font-mono-code text-[12px] placeholder:text-[var(--mac-tertiary)] focus:border-[var(--mac-accent)] focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={addCustomRoot}
                    className="mac-btn"
                  >
                    <Plus className="h-3.5 w-3.5" />
                    <span>添加</span>
                  </button>
                </div>

                {roots.length > 0 && (
                  <div className="space-y-1.5 pt-1">
                    {roots.map((r) => (
                      <div
                        key={r}
                        style={{
                          backgroundColor: "var(--mac-sidebar-bg)",
                          borderColor: "var(--mac-separator)",
                          color: "var(--mac-label)",
                        }}
                        className="flex items-center justify-between rounded-[7px] border px-3 py-1.5 font-mono-code text-[12px]"
                      >
                        <span className="truncate">{r}</span>
                        <button
                          type="button"
                          onClick={() =>
                            setRoots((prev) => prev.filter((x) => x !== r))
                          }
                          className="text-[var(--mac-tertiary)] hover:text-[var(--mac-red)] cursor-pointer"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div className="space-y-1.5 pt-2">
                <label className="text-[12.5px] font-semibold">
                  Markdown 待办真源目录（可直接指向 Obsidian 目录）
                </label>
                <input
                  type="text"
                  value={notesDir}
                  onChange={(e) => setNotesDir(e.target.value)}
                  style={{
                    backgroundColor: "var(--mac-sidebar-bg)",
                    borderColor: "var(--mac-separator-strong)",
                    color: "var(--mac-label)",
                  }}
                  className="w-full rounded-[7px] border px-3 py-1.5 font-mono-code text-[12px] focus:border-[var(--mac-accent)] focus:outline-none"
                />
                {discovery && discovery.suggested_notes_dirs.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                    <span
                      className="text-[11px]"
                      style={{ color: "var(--mac-green)" }}
                    >
                      发现已有待办目录：
                    </span>
                    {discovery.suggested_notes_dirs.map((dir) => {
                      const active = notesDir.trim() === dir;
                      return (
                        <button
                          key={dir}
                          type="button"
                          onClick={() => setNotesDir(dir)}
                          style={
                            active
                              ? {
                                  backgroundColor: "var(--mac-accent-soft)",
                                  borderColor: "var(--mac-accent)",
                                  color: "var(--mac-accent)",
                                }
                              : {
                                  backgroundColor: "var(--mac-card-bg)",
                                  borderColor: "var(--mac-separator-strong)",
                                  color: "var(--mac-secondary)",
                                }
                          }
                          className="inline-flex items-center gap-1 rounded-[6px] border px-2 py-0.5 font-mono-code text-[11.5px] transition-colors cursor-pointer"
                        >
                          {active && <Check className="h-3 w-3" />}
                          <span>{dir}</span>
                        </button>
                      );
                    })}
                  </div>
                )}
                <p
                  className="text-[11.5px]"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  默认按凌晨 04:00 切分每日标准 Markdown 文件{" "}
                  <span className="font-mono-code">todo-YYYY-MM-DD.md</span>
                </p>
              </div>
            </>
          )}

          {step === 2 && (
            <div className="space-y-3">
              <div className="flex items-center justify-between">
                <p
                  className="text-[12px]"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  {isMac ? (
                    <>
                      自动从 macOS Login Shell 读取真实{" "}
                      <span className="font-mono-code">$PATH</span>：
                    </>
                  ) : (
                    <>
                      自动探测本机系统{" "}
                      <span className="font-mono-code">PATH</span>{" "}
                      与常见工具目录：
                    </>
                  )}
                </p>
                <button
                  type="button"
                  disabled={checkingEnv}
                  onClick={handleReCheck}
                  className="mac-btn !py-1 !text-[11.5px]"
                >
                  <RefreshCw
                    className={`h-3 w-3 ${checkingEnv ? "animate-spin" : ""}`}
                  />
                  <span>重新检测</span>
                </button>
              </div>

              {checkingEnv && !envReport ? (
                <div
                  className="flex items-center justify-center py-8 gap-2 text-[12px]"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  <Loader2 className="h-4 w-4 animate-spin" />
                  <span>正在探测本机 git 与 Coding Agent 工具链…</span>
                </div>
              ) : (
                <div className="space-y-2.5">
                  <div
                    style={{
                      backgroundColor: "var(--mac-sidebar-bg)",
                      borderColor: "var(--mac-separator)",
                    }}
                    className="flex items-center justify-between rounded-[9px] border px-3.5 py-2.5"
                  >
                    <div className="flex items-center gap-2">
                      <CheckCircle2
                        className="h-4 w-4"
                        style={{
                          color: envReport?.resolved_git_path
                            ? "var(--mac-green)"
                            : "var(--mac-orange)",
                        }}
                      />
                      <span className="text-[12.5px] font-semibold">
                        git（只读状态扫描）
                      </span>
                    </div>
                    <span
                      className="font-mono-code text-[11.5px]"
                      style={{ color: "var(--mac-secondary)" }}
                    >
                      {envReport?.resolved_git_path ?? "未检测到（Todo 仍可用）"}
                    </span>
                  </div>

                  <div
                    style={{
                      backgroundColor: "var(--mac-sidebar-bg)",
                      borderColor: "var(--mac-separator)",
                    }}
                    className="rounded-[9px] border p-3.5 space-y-2"
                  >
                    <div
                      className="text-[12px] font-semibold"
                      style={{ color: "var(--mac-secondary)" }}
                    >
                      已探测到的本机 AI Agent / 编辑器
                    </div>
                    {envReport && envReport.detected_agents.length > 0 ? (
                      <div className="space-y-1.5">
                        {envReport.detected_agents.map((tool) => (
                          <div
                            key={tool.name}
                            className="flex items-center justify-between text-[12px]"
                          >
                            <span
                              className="inline-flex items-center gap-1.5 font-medium"
                              style={{ color: "var(--mac-green)" }}
                            >
                              <Check className="h-3.5 w-3.5" />
                              {tool.name}
                            </span>
                            <span
                              className="font-mono-code text-[11.5px] truncate max-w-[300px]"
                              style={{ color: "var(--mac-secondary)" }}
                            >
                              {tool.path}
                            </span>
                          </div>
                        ))}
                      </div>
                    ) : (
                      <p
                        className="text-[12px]"
                        style={{ color: "var(--mac-secondary)" }}
                      >
                        暂未检测到 claude / codex / cursor CLI（不影响核心看板运行）
                      </p>
                    )}
                  </div>
                </div>
              )}
            </div>
          )}

          {step === 3 && (
            <div className="space-y-3">
              <div className="space-y-1">
                <h3 className="text-[13.5px] font-semibold">
                  一键授权连接你的 AI Agent
                </h3>
                <p
                  className="text-[12px] leading-relaxed"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  无需打开终端、无需逐仓配置。点击下方任意 Agent 的「授权接入」，即可通过官方 MCP 与全局 Hooks 协议自动捕获编码任务并实时同步待办。
                </p>
              </div>

              <AgentConnectPanel
                compact
                connectors={agentConnectors}
                autoTodoMode={config.auto_todo?.mode ?? "auto"}
                onChangeAutoTodoMode={async (mode) => {
                  await onUpdateConfig({
                    ...config,
                    auto_todo: {
                      ...(config.auto_todo ?? { merge_window_minutes: 45 }),
                      mode,
                    },
                  });
                }}
                onConnect={onConnectAgent}
                onDisconnect={onDisconnectAgent}
                onRefresh={onRefreshAgents}
              />
            </div>
          )}
        </div>

        {/* Sticky Footer (ALWAYS visible & clickable) */}
        <div
          style={{
            backgroundColor: "var(--mac-toolbar-bg)",
            borderColor: "var(--mac-separator)",
          }}
          className="flex items-center justify-between border-t px-5 py-3 shrink-0"
        >
          <button
            type="button"
            onClick={onClose}
            className="text-[12px] hover:underline cursor-pointer"
            style={{ color: "var(--mac-secondary)" }}
          >
            稍后配置
          </button>

          <div className="flex items-center gap-2">
            {step > 1 && (
              <button
                type="button"
                onClick={() => setStep((s) => (s === 3 ? 2 : 1))}
                className="mac-btn"
              >
                上一步
              </button>
            )}
            {step === 1 && (
              <button
                type="button"
                disabled={roots.length === 0}
                onClick={handleSaveStep1}
                className="mac-btn-primary disabled:opacity-40"
              >
                <span>下一步</span>
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            )}
            {step === 2 && (
              <button
                type="button"
                onClick={() => setStep(3)}
                className="mac-btn-primary"
              >
                <span>下一步</span>
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            )}
            {step === 3 && (
              <button
                type="button"
                onClick={onClose}
                className="mac-btn-primary !px-4"
              >
                完成并进入工作台
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
