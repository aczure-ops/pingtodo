import { useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  Loader2,
  Plug,
  RefreshCw,
  Sparkles,
  Unplug,
} from "lucide-react";
import type {
  AgentConnectionStatus,
  AgentKind,
  AutoTodoMode,
} from "../types";

interface AgentMeta {
  kind: AgentKind;
  name: string;
  subtitle: string;
  supportsHooks: boolean;
}

const AGENT_META_LIST: AgentMeta[] = [
  {
    kind: "claude_code",
    name: "Claude Code",
    subtitle: "官方 MCP + 全局 Hooks（UserPrompt / Edit / Stop）",
    supportsHooks: true,
  },
  {
    kind: "codex",
    name: "Codex",
    subtitle: "官方 MCP + 全局 Hooks（零终端手动配置）",
    supportsHooks: true,
  },
  {
    kind: "cursor",
    name: "Cursor",
    subtitle: "全局 mcp.json + hooks.json 原子合并接入",
    supportsHooks: true,
  },
  {
    kind: "antigravity",
    name: "Antigravity",
    subtitle: "官方 MCP 协议直连（自动发现 5 个任务工具）",
    supportsHooks: false,
  },
  {
    kind: "dsh",
    name: "DSH (DeepSeek Harness)",
    subtitle: "官方 Cordis MCP 插件注入 + 只读会话验收扫描",
    supportsHooks: false,
  },
  {
    kind: "opencode",
    name: "OpenCode",
    subtitle: "官方 opencode.json MCP 直连 + 本地会话续接与验收",
    supportsHooks: false,
  },
];

const AUTO_TODO_MODES: Array<{
  mode: AutoTodoMode;
  label: string;
  desc: string;
}> = [
  {
    mode: "auto",
    label: "全自动无感",
    desc: "Agent 实际改代码时自动创建「进行中」待办，同仓 45 分钟内自动折叠，提交或结束时自动打勾。",
  },
  {
    mode: "suggest",
    label: "仅建议待确认",
    desc: "检测到 Agent 开始编码时，仅在待办上方弹出轻量提示条，由你一键确认是否加入。",
  },
  {
    mode: "off",
    label: "关闭",
    desc: "关闭自动捕获，仅保留手动管理或 Agent 主动调用 MCP 工具更新待办。",
  },
];

export interface AgentConnectPanelProps {
  connectors: AgentConnectionStatus[];
  autoTodoMode: AutoTodoMode;
  onChangeAutoTodoMode: (mode: AutoTodoMode) => Promise<void> | void;
  onConnect: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  onDisconnect: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  onRefresh?: () => Promise<AgentConnectionStatus[]>;
  compact?: boolean;
}

export function AgentConnectPanel({
  connectors,
  autoTodoMode,
  onChangeAutoTodoMode,
  onConnect,
  onDisconnect,
  onRefresh,
  compact = false,
}: AgentConnectPanelProps) {
  const [busyAgent, setBusyAgent] = useState<AgentKind | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [feedback, setFeedback] = useState<{
    kind: "success" | "error";
    message: string;
  } | null>(null);

  const statusByAgent = new Map<AgentKind, AgentConnectionStatus>();
  for (const item of connectors) {
    statusByAgent.set(item.agent, item);
  }

  const activeModeMeta =
    AUTO_TODO_MODES.find((m) => m.mode === autoTodoMode) ?? AUTO_TODO_MODES[0];

  const handleToggleAgent = async (
    meta: AgentMeta,
    isConnected: boolean,
  ) => {
    setBusyAgent(meta.kind);
    setFeedback(null);
    try {
      if (isConnected) {
        await onDisconnect(meta.kind);
        setFeedback({
          kind: "success",
          message: `已断开 ${meta.name} 的协议接入，原配置保持完整。`,
        });
      } else {
        await onConnect(meta.kind);
        setFeedback({
          kind: "success",
          message: `${meta.name} 已授权接入（写入前已自动生成 .pingtodo.bak 备份）。`,
        });
      }
    } catch (err) {
      setFeedback({
        kind: "error",
        message: `${meta.name} 操作失败：${err instanceof Error ? err.message : String(err)}`,
      });
    } finally {
      setBusyAgent(null);
    }
  };

  const handleRefresh = async () => {
    if (!onRefresh) return;
    setRefreshing(true);
    try {
      await onRefresh();
    } finally {
      setRefreshing(false);
    }
  };

  return (
    <div className={compact ? "space-y-3" : "space-y-4"}>
      {/* Top: Auto-Todo Mode macOS Segmented Control */}
      <div
        className="rounded-[10px] border p-3.5 space-y-2.5"
        style={{
          backgroundColor: "var(--mac-card-bg)",
          borderColor: "var(--mac-separator)",
        }}
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-1.5">
            <Sparkles
              className="h-3.5 w-3.5"
              style={{ color: "var(--mac-accent)" }}
            />
            <span
              className="text-[12.5px] font-semibold"
              style={{ color: "var(--mac-label)" }}
            >
              无感 Todo 模式
            </span>
          </div>

          <div
            className="mac-segmented"
            role="radiogroup"
            aria-label="无感 Todo 模式"
          >
            {AUTO_TODO_MODES.map((item) => (
              <button
                key={item.mode}
                type="button"
                role="radio"
                aria-checked={autoTodoMode === item.mode}
                data-active={autoTodoMode === item.mode}
                onClick={() => void onChangeAutoTodoMode(item.mode)}
                className="mac-segment-btn"
              >
                {item.label}
              </button>
            ))}
          </div>
        </div>

        <p
          className="text-[11.5px] leading-relaxed"
          style={{ color: "var(--mac-secondary)" }}
        >
          {activeModeMeta.desc}
        </p>
      </div>

      {/* Section Header + Refresh */}
      <div className="flex items-center justify-between">
        <span
          className="text-[12px] font-semibold"
          style={{ color: "var(--mac-label)" }}
        >
          一键官方协议授权（无需打开终端）
        </span>
        {onRefresh && (
          <button
            type="button"
            disabled={refreshing}
            onClick={() => void handleRefresh()}
            className="inline-flex items-center gap-1 text-[11.5px] hover:opacity-80 cursor-pointer disabled:opacity-50"
            style={{ color: "var(--mac-secondary)" }}
          >
            <RefreshCw
              className={`h-3 w-3 ${refreshing ? "animate-spin" : ""}`}
            />
            <span>重新检测</span>
          </button>
        )}
      </div>

      {/* Inline Feedback Toast */}
      {feedback && (
        <div
          className="flex items-start gap-2 rounded-[8px] border px-3 py-2 text-[11.5px]"
          style={{
            backgroundColor:
              feedback.kind === "success"
                ? "var(--mac-green-soft)"
                : "var(--mac-red-soft)",
            borderColor: "var(--mac-separator)",
            color:
              feedback.kind === "success"
                ? "var(--mac-green)"
                : "var(--mac-red)",
          }}
        >
          {feedback.kind === "success" ? (
            <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0" />
          ) : (
            <AlertCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
          )}
          <span className="leading-snug">{feedback.message}</span>
        </div>
      )}

      {/* 4 Clean Agent Cards */}
      <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
        {AGENT_META_LIST.map((meta) => {
          const status = statusByAgent.get(meta.kind);
          const installed = status?.installed ?? false;
          const mcpConnected = status?.mcp_connected ?? false;
          const hooksConnected = status?.hooks_connected ?? false;
          const isConnected = meta.supportsHooks
            ? mcpConnected || hooksConnected
            : mcpConnected;
          const isBusy = busyAgent === meta.kind;

          return (
            <div
              key={meta.kind}
              className="flex flex-col justify-between gap-3 rounded-[10px] border p-3 transition-colors"
              style={{
                backgroundColor: "var(--mac-card-bg)",
                borderColor: isConnected
                  ? "rgba(48, 209, 88, 0.35)"
                  : "var(--mac-separator)",
              }}
            >
              <div className="space-y-1.5">
                <div className="flex items-center justify-between gap-2">
                  <span
                    className="text-[13px] font-semibold truncate"
                    style={{ color: "var(--mac-label)" }}
                  >
                    {meta.name}
                  </span>
                  <span
                    className="inline-flex items-center rounded-full px-2 py-0.5 text-[10.5px] font-medium shrink-0"
                    style={{
                      backgroundColor: installed
                        ? "var(--mac-green-soft)"
                        : "var(--mac-control-bg)",
                      color: installed
                        ? "var(--mac-green)"
                        : "var(--mac-tertiary)",
                    }}
                  >
                    {installed ? "已安装" : "未检测到"}
                  </span>
                </div>

                <p
                  className="text-[11px] leading-snug"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  {meta.subtitle}
                </p>

                {/* MCP & Hooks Connection Dots */}
                <div className="flex items-center gap-3 pt-0.5 text-[11px]">
                  <span
                    className="inline-flex items-center gap-1.5"
                    style={{
                      color: mcpConnected
                        ? "var(--mac-label)"
                        : "var(--mac-tertiary)",
                    }}
                  >
                    <span
                      className="h-2 w-2 rounded-full"
                      style={{
                        backgroundColor: mcpConnected
                          ? "var(--mac-green)"
                          : "var(--mac-separator-strong)",
                      }}
                    />
                    MCP
                  </span>

                  {meta.supportsHooks && (
                    <span
                      className="inline-flex items-center gap-1.5"
                      style={{
                        color: hooksConnected
                          ? "var(--mac-label)"
                          : "var(--mac-tertiary)",
                      }}
                    >
                      <span
                        className="h-2 w-2 rounded-full"
                        style={{
                          backgroundColor: hooksConnected
                            ? "var(--mac-green)"
                            : "var(--mac-separator-strong)",
                        }}
                      />
                      Hooks
                    </span>
                  )}
                </div>
              </div>

              <div className="flex items-center justify-between gap-2 pt-1 border-t border-[var(--mac-separator)]">
                <span
                  className="text-[10.5px] truncate"
                  style={{ color: "var(--mac-tertiary)" }}
                  title={status?.status_detail ?? ""}
                >
                  {status?.status_detail ?? (installed ? "待授权接入" : "安装后可一键接入")}
                </span>

                <button
                  type="button"
                  disabled={isBusy || busyAgent !== null}
                  onClick={() => void handleToggleAgent(meta, isConnected)}
                  className={
                    isConnected
                      ? "mac-btn !py-1 !px-2.5 !text-[11.5px] shrink-0 disabled:opacity-50"
                      : "mac-btn-primary !py-1 !px-2.5 !text-[11.5px] shrink-0 disabled:opacity-50"
                  }
                >
                  {isBusy ? (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  ) : isConnected ? (
                    <Unplug className="h-3 w-3 opacity-80" />
                  ) : (
                    <Plug className="h-3 w-3" />
                  )}
                  <span>{isConnected ? "断开撤销" : "授权接入"}</span>
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
