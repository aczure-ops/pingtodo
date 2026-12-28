import { useState } from "react";
import {
  Archive,
  Flame,
  Plus,
  Scissors,
  Trash2,
  X,
} from "lucide-react";
import type { CarryoverDecision, TodoItem } from "../types";

interface CarryoverModalProps {
  items: TodoItem[];
  onResolve: (item: TodoItem, decision: CarryoverDecision) => Promise<void>;
  onClose: () => void;
}

type Mode = "choose" | "split";

export function CarryoverModal({
  items,
  onResolve,
  onClose,
}: CarryoverModalProps) {
  const [activeIndex, setActiveIndex] = useState(0);
  const [mode, setMode] = useState<Mode>("choose");
  const [subtasks, setSubtasks] = useState<string[]>(["", ""]);
  const [submitting, setSubmitting] = useState(false);

  const current = items[activeIndex];
  if (!current) {
    return null;
  }

  const validSubtasks = subtasks.map((s) => s.trim()).filter(Boolean);
  const canSubmitSplit = validSubtasks.length >= 2 && validSubtasks.length <= 5;

  const advanceOrClose = () => {
    setMode("choose");
    setSubtasks(["", ""]);
    if (items.length <= 1) {
      onClose();
    } else if (activeIndex >= items.length - 1) {
      setActiveIndex(Math.max(0, items.length - 2));
    }
  };

  const handleAction = async (decision: CarryoverDecision) => {
    setSubmitting(true);
    try {
      await onResolve(current, decision);
      advanceOrClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-xs p-4"
      role="dialog"
      aria-modal="true"
      aria-label="连续 3 日断舍离裁决"
    >
      <div className="w-full max-w-lg rounded-xl border border-amber-500/30 bg-[var(--sc-bg-elevated)] shadow-2xl overflow-hidden">
        {/* Header */}
        <div className="flex items-center justify-between border-b border-[var(--sc-border)] px-5 py-3.5">
          <div className="flex items-center gap-2">
            <span className="flex h-6 w-6 items-center justify-center rounded-md bg-amber-500/15 text-amber-400">
              <Flame className="h-3.5 w-3.5" />
            </span>
            <div>
              <h2 className="text-sm font-semibold text-[var(--sc-text-primary)]">
                连续 3 日断舍离裁决
              </h2>
              <p className="text-[11px] text-[var(--sc-text-muted)] tabular-nums">
                待裁决 {activeIndex + 1} / {items.length} · 禁止静默拖延，必须三选一闭环
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-md p-1 text-[var(--sc-text-muted)] hover:bg-[var(--sc-bg-hover)] hover:text-[var(--sc-text-primary)] cursor-pointer"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Target Task Preview */}
        <div className="px-5 pt-4">
          <div className="rounded-lg border border-amber-500/25 bg-amber-500/[0.05] p-3">
            <div className="flex items-center justify-between gap-2 mb-1">
              <span className="rounded bg-amber-500/20 px-1.5 py-0.5 text-[10px] font-semibold text-amber-300 tabular-nums">
                {current.priority} · 已结转 {current.carry_count} 天
              </span>
              <span className="font-mono-code text-[10px] text-[var(--sc-text-muted)]">
                {current.id}
              </span>
            </div>
            <p className="text-[13px] font-medium text-[var(--sc-text-primary)] leading-relaxed">
              {current.title}
            </p>
          </div>
        </div>

        {/* Body */}
        <div className="p-5">
          {mode === "choose" ? (
            <div className="space-y-2.5">
              <button
                type="button"
                disabled={submitting}
                onClick={() => setMode("split")}
                className="w-full flex items-start gap-3 rounded-lg border border-[var(--sc-border)] bg-[var(--sc-bg-card)] p-3 text-left hover:border-blue-500/45 hover:bg-[var(--sc-bg-hover)] transition-colors cursor-pointer"
              >
                <span className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-blue-500/15 text-blue-400">
                  <Scissors className="h-4 w-4" />
                </span>
                <div>
                  <div className="text-xs font-semibold text-[var(--sc-text-primary)]">
                    出口 A · 拆分为 2–5 个可执行的子步骤
                  </div>
                  <p className="mt-0.5 text-[11px] text-[var(--sc-text-muted)]">
                    原任务原地标记为「已拆解」，下方生成颗粒度更小的子任务（carry 重置为 0）
                  </p>
                </div>
              </button>

              <button
                type="button"
                disabled={submitting}
                onClick={() => handleAction({ action: "archive_icebox" })}
                className="w-full flex items-start gap-3 rounded-lg border border-[var(--sc-border)] bg-[var(--sc-bg-card)] p-3 text-left hover:border-sky-500/45 hover:bg-[var(--sc-bg-hover)] transition-colors cursor-pointer"
              >
                <span className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-sky-500/15 text-sky-400">
                  <Archive className="h-4 w-4" />
                </span>
                <div>
                  <div className="text-xs font-semibold text-[var(--sc-text-primary)]">
                    出口 B · 归档移入 icebox.md 冷冻池
                  </div>
                  <p className="mt-0.5 text-[11px] text-[var(--sc-text-muted)]">
                    连带缩进子备注原子追加至 icebox.md 并附来源日期，从今日清单移除释放焦点
                  </p>
                </div>
              </button>

              <button
                type="button"
                disabled={submitting}
                onClick={() => handleAction({ action: "drop" })}
                className="w-full flex items-start gap-3 rounded-lg border border-[var(--sc-border)] bg-[var(--sc-bg-card)] p-3 text-left hover:border-red-500/45 hover:bg-[var(--sc-bg-hover)] transition-colors cursor-pointer"
              >
                <span className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-red-500/15 text-red-400">
                  <Trash2 className="h-4 w-4" />
                </span>
                <div>
                  <div className="text-xs font-semibold text-[var(--sc-text-primary)]">
                    出口 C · 直接划掉放弃
                  </div>
                  <p className="mt-0.5 text-[11px] text-[var(--sc-text-muted)]">
                    原地标记为 <span className="font-mono-code">- [-] ~~...~~</span>，明日不再结转
                  </p>
                </div>
              </button>
            </div>
          ) : (
            <div className="space-y-3">
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-[var(--sc-text-secondary)]">
                  拆分为 2–5 个最小可执行子任务：
                </span>
                {subtasks.length < 5 && (
                  <button
                    type="button"
                    onClick={() => setSubtasks((prev) => [...prev, ""])}
                    className="inline-flex items-center gap-1 rounded px-2 py-0.5 text-[11px] text-blue-400 hover:bg-blue-500/10 cursor-pointer"
                  >
                    <Plus className="h-3 w-3" />
                    添加一步
                  </button>
                )}
              </div>

              <div className="space-y-2">
                {subtasks.map((val, idx) => (
                  <div key={idx} className="flex items-center gap-2">
                    <span className="w-5 text-right font-mono-code text-[11px] text-[var(--sc-text-muted)] tabular-nums">
                      {idx + 1}.
                    </span>
                    <input
                      type="text"
                      value={val}
                      onChange={(e) =>
                        setSubtasks((prev) =>
                          prev.map((s, i) => (i === idx ? e.target.value : s)),
                        )
                      }
                      placeholder={`子步骤 ${idx + 1}（30 分钟内可完成）`}
                      className="flex-1 rounded-md border border-[var(--sc-border)] bg-[var(--sc-bg-card)] px-2.5 py-1.5 text-xs text-[var(--sc-text-primary)] placeholder:text-[var(--sc-text-muted)] focus:border-blue-500/50 focus:outline-none"
                    />
                    {subtasks.length > 2 && (
                      <button
                        type="button"
                        onClick={() =>
                          setSubtasks((prev) => prev.filter((_, i) => i !== idx))
                        }
                        className="rounded p-1 text-[var(--sc-text-muted)] hover:text-red-400 cursor-pointer"
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>
                ))}
              </div>

              <div className="flex items-center justify-end gap-2 pt-2">
                <button
                  type="button"
                  onClick={() => setMode("choose")}
                  className="rounded-md border border-[var(--sc-border)] px-3 py-1.5 text-xs text-[var(--sc-text-secondary)] hover:bg-[var(--sc-bg-hover)] cursor-pointer"
                >
                  返回重选
                </button>
                <button
                  type="button"
                  disabled={!canSubmitSplit || submitting}
                  onClick={() =>
                    handleAction({ action: "split", subtasks: validSubtasks })
                  }
                  className="rounded-md bg-blue-500 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-blue-400 disabled:opacity-40 disabled:cursor-not-allowed cursor-pointer"
                >
                  确认拆解（{validSubtasks.length} 条）
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
