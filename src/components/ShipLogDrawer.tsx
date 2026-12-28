import { useEffect, useMemo, useState } from "react";
import {
  Check,
  Clock,
  Copy,
  FileText,
  GitCommitHorizontal,
  X,
} from "lucide-react";
import type { ShipLogReport, TodoDocument } from "../types";

interface ShipLogDrawerProps {
  open: boolean;
  date: string;
  dayRolloverHour: number;
  todoDoc?: TodoDocument;
  onGenerate: (date: string) => Promise<ShipLogReport>;
  onClose: () => void;
}

function buildInstantFallbackMarkdown(
  date: string,
  dayRolloverHour: number,
  todoDoc?: TodoDocument,
): string {
  const padH = String(dayRolloverHour).padStart(2, "0");
  const items = todoDoc?.items ?? [];
  const completed = items.filter((i) => i.status === "done");
  const remaining = items.filter(
    (i) => i.status === "pending" || i.status === "doing",
  );

  const lines: string[] = [
    `## Ship Log ${date}`,
    "",
    "### 今日完成待办 (Completed Tasks)",
  ];
  if (completed.length === 0) {
    lines.push("- (无)");
  } else {
    for (const it of completed) {
      const shaPart = it.commit_sha ? ` (\`commit:${it.commit_sha}\`)` : "";
      lines.push(`- [x] [${it.priority}] ${it.title}${shaPart}`);
    }
  }

  lines.push(
    "",
    "### 跨仓代码提交明细 (Commits by Repo)",
    "- (无额外未关联提交)",
    "",
    "### 明日待续 (Carry-over Preview)",
  );
  if (remaining.length === 0) {
    lines.push(`- (今日待办已全部清零 · 窗口 ${padH}:00)`);
  } else {
    for (const it of remaining) {
      const mark = it.status === "doing" ? "~" : " ";
      lines.push(`- [${mark}] ${it.title}`);
    }
  }

  return lines.join("\n");
}

export function ShipLogDrawer({
  open,
  date,
  dayRolloverHour,
  todoDoc,
  onGenerate,
  onClose,
}: ShipLogDrawerProps) {
  const [report, setReport] = useState<ShipLogReport | null>(null);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setError(null);
    onGenerate(date)
      .then((res) => {
        if (!cancelled) setReport(res);
      })
      .catch((err) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, date, onGenerate]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  const instantMarkdown = useMemo(
    () => buildInstantFallbackMarkdown(date, dayRolloverHour, todoDoc),
    [date, dayRolloverHour, todoDoc],
  );

  if (!open) return null;

  const padH = String(dayRolloverHour).padStart(2, "0");
  const activeReport = report?.date === date ? report : null;
  const displayedMarkdown = activeReport?.markdown ?? instantMarkdown;
  const completedCount =
    activeReport?.completed_todos ?? todoDoc?.counts.done ?? 0;

  const handleCopy = async () => {
    if (!displayedMarkdown) return;
    try {
      await navigator.clipboard.writeText(displayedMarkdown);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      // Ignore clipboard failure
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end bg-black/35 backdrop-blur-[3px]"
      onClick={onClose}
    >
      <aside
        onClick={(e) => e.stopPropagation()}
        style={{
          backgroundColor: "var(--mac-canvas-bg)",
          borderLeft: "0.5px solid var(--mac-separator-strong)",
          boxShadow: "-16px 0 44px rgba(0, 0, 0, 0.28)",
          color: "var(--mac-label)",
        }}
        className="animate-drawer-slide-in flex h-full w-full max-w-[560px] flex-col"
      >
        {/* Header */}
        <header className="apple-glass-toolbar flex items-center justify-between px-5 py-3.5 shrink-0">
          <div className="flex items-center gap-2.5">
            <span
              style={{
                backgroundColor: "var(--mac-green-soft)",
                color: "var(--mac-green)",
              }}
              className="flex h-7 w-7 items-center justify-center rounded-[8px]"
            >
              <FileText className="h-4 w-4" />
            </span>
            <div>
              <h2 className="text-[14.5px] font-semibold tracking-[-0.015em]">
                今日小结 · {date}
              </h2>
              <p
                className="flex items-center gap-1 text-[11px] tabular-nums"
                style={{ color: "var(--mac-tertiary)" }}
              >
                <Clock className="h-3 w-3" />
                <span>
                  逻辑日窗口：[{date} {padH}:00, 次日 {padH}:00) · 纯本地事实清单
                </span>
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            title="关闭 (Esc)"
            className="apple-glass-pill !p-1.5"
          >
            <X className="h-3.5 w-3.5 opacity-75" />
          </button>
        </header>

        {/* Summary KPI Strip */}
        <div
          className="grid grid-cols-3 gap-2.5 px-5 py-3 shrink-0"
          style={{ borderBottom: "0.5px solid var(--mac-separator)" }}
        >
          <div
            style={{
              backgroundColor: "var(--mac-sidebar-bg)",
              borderColor: "var(--mac-separator)",
            }}
            className="rounded-[10px] border px-3 py-2"
          >
            <div
              className="text-[10.5px]"
              style={{ color: "var(--mac-tertiary)" }}
            >
              活跃仓库
            </div>
            <div className="mt-0.5 text-[16px] font-semibold tabular-nums">
              {activeReport?.repo_count ?? 0}
            </div>
          </div>
          <div
            style={{
              backgroundColor: "var(--mac-sidebar-bg)",
              borderColor: "var(--mac-separator)",
            }}
            className="rounded-[10px] border px-3 py-2"
          >
            <div
              className="text-[10.5px]"
              style={{ color: "var(--mac-tertiary)" }}
            >
              本人提交
            </div>
            <div
              className="mt-0.5 text-[16px] font-semibold tabular-nums"
              style={{ color: "var(--mac-accent)" }}
            >
              {activeReport?.commit_count ?? 0}
            </div>
          </div>
          <div
            style={{
              backgroundColor: "var(--mac-sidebar-bg)",
              borderColor: "var(--mac-separator)",
            }}
            className="rounded-[10px] border px-3 py-2"
          >
            <div
              className="text-[10.5px]"
              style={{ color: "var(--mac-tertiary)" }}
            >
              完成待办
            </div>
            <div
              className="mt-0.5 text-[16px] font-semibold tabular-nums"
              style={{ color: "var(--mac-green)" }}
            >
              {completedCount}
            </div>
          </div>
        </div>

        {/* Pure Zero-Latency Fact List Content */}
        <div className="flex-1 min-h-0 overflow-y-auto sc-scroll p-5 space-y-4">
          {error && (
            <div
              style={{
                backgroundColor: "var(--mac-red-soft)",
                color: "var(--mac-red)",
              }}
              className="rounded-[10px] px-3.5 py-2 text-[12px]"
            >
              {error}
            </div>
          )}

          <pre
            style={{
              backgroundColor: "var(--mac-sidebar-bg)",
              borderColor: "var(--mac-separator)",
              color: "var(--mac-label)",
            }}
            className="whitespace-pre-wrap break-words rounded-[12px] border p-4 font-mono-code text-[12px] leading-relaxed"
          >
            {displayedMarkdown}
          </pre>

          {activeReport && activeReport.repo_groups.length > 0 && (
            <div className="space-y-2">
              <h3
                className="text-[11px] font-semibold tracking-wide"
                style={{ color: "var(--mac-tertiary)" }}
              >
                各仓库真实 Git 提交记录（已按 SHA 去重）
              </h3>
              {activeReport.repo_groups.map((group) => (
                <div
                  key={group.repo_name}
                  style={{
                    backgroundColor: "var(--mac-sidebar-bg)",
                    borderColor: "var(--mac-separator)",
                  }}
                  className="rounded-[11px] border p-3"
                >
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="text-[12.5px] font-semibold">
                      {group.repo_name}
                    </span>
                    <span
                      className="text-[10.5px] tabular-nums"
                      style={{ color: "var(--mac-tertiary)" }}
                    >
                      {group.commits.length} 次提交
                    </span>
                  </div>
                  <ul className="space-y-1">
                    {group.commits.map((c) => (
                      <li
                        key={c.full_sha}
                        className="flex items-center gap-2 text-[11.5px]"
                        style={{ color: "var(--mac-secondary)" }}
                      >
                        <GitCommitHorizontal
                          className="h-3 w-3 shrink-0"
                          style={{ color: "var(--mac-green)" }}
                        />
                        <span
                          className="font-mono-code text-[10.5px] shrink-0"
                          style={{ color: "var(--mac-green)" }}
                        >
                          {c.short_sha}
                        </span>
                        <span className="truncate">{c.subject}</span>
                      </li>
                    ))}
                  </ul>
                </div>
              ))}
            </div>
          )}
        </div>

        {/* Clean Bottom Footer: ONLY 复制 Markdown + 关闭 */}
        <footer
          className="flex items-center justify-end gap-2.5 px-5 py-3 shrink-0"
          style={{
            backgroundColor: "var(--mac-toolbar-bg)",
            borderTop: "0.5px solid var(--mac-separator)",
          }}
        >
          <button
            type="button"
            onClick={onClose}
            className="mac-btn !px-4 !py-1.5 !text-[12.5px]"
          >
            关闭
          </button>
          <button
            type="button"
            disabled={!displayedMarkdown}
            onClick={() => void handleCopy()}
            className="mac-btn-primary !px-4 !py-1.5 !text-[12.5px] disabled:opacity-40"
          >
            {copied ? (
              <>
                <Check className="h-3.5 w-3.5 stroke-[2.5]" />
                <span>已复制 Markdown</span>
              </>
            ) : (
              <>
                <Copy className="h-3.5 w-3.5" />
                <span>复制 Markdown</span>
              </>
            )}
          </button>
        </footer>
      </aside>
    </div>
  );
}
