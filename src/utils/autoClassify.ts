import type { AgentKind, TodoItem, TodoPriority } from "../types";

export type TodoGroupBy = "priority" | "category" | "project";

export interface SemanticTone {
  fg: string;
  bg: string;
  dot: string;
}

const TONE_RED: SemanticTone = {
  fg: "var(--mac-red)",
  bg: "var(--mac-red-soft)",
  dot: "var(--mac-red)",
};
const TONE_ORANGE: SemanticTone = {
  fg: "var(--mac-orange)",
  bg: "var(--mac-orange-soft)",
  dot: "var(--mac-orange)",
};
const TONE_GREEN: SemanticTone = {
  fg: "var(--mac-green)",
  bg: "var(--mac-green-soft)",
  dot: "var(--mac-green)",
};
const TONE_TEAL: SemanticTone = {
  fg: "var(--mac-teal)",
  bg: "var(--mac-teal-soft)",
  dot: "var(--mac-teal)",
};
const TONE_CYAN: SemanticTone = {
  fg: "var(--mac-cyan)",
  bg: "var(--mac-cyan-soft)",
  dot: "var(--mac-cyan)",
};
const TONE_INDIGO: SemanticTone = {
  fg: "var(--mac-indigo)",
  bg: "var(--mac-indigo-soft)",
  dot: "var(--mac-indigo)",
};
const TONE_PURPLE: SemanticTone = {
  fg: "var(--mac-purple)",
  bg: "var(--mac-purple-soft)",
  dot: "var(--mac-purple)",
};
const TONE_PINK: SemanticTone = {
  fg: "var(--mac-pink)",
  bg: "var(--mac-pink-soft)",
  dot: "var(--mac-pink)",
};
const TONE_MINT: SemanticTone = {
  fg: "var(--mac-mint)",
  bg: "var(--mac-mint-soft)",
  dot: "var(--mac-mint)",
};
const TONE_NEUTRAL: SemanticTone = {
  fg: "var(--mac-secondary)",
  bg: "var(--mac-recessed-bg)",
  dot: "var(--mac-tertiary)",
};

const HASH_PALETTE: SemanticTone[] = [
  TONE_TEAL,
  TONE_PURPLE,
  TONE_GREEN,
  TONE_ORANGE,
  TONE_INDIGO,
  TONE_PINK,
  TONE_MINT,
  TONE_CYAN,
];

function hashString(input: string): number {
  let h = 2166136261;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/** Apple System semantic color for priority badges & filter pills. */
export function getPriorityTone(priority: TodoPriority): SemanticTone {
  if (priority === "P0") return TONE_RED;
  if (priority === "P1") return TONE_ORANGE;
  return TONE_NEUTRAL;
}

/** Apple Reminders-style distinct semantic color for each category/tag. */
export function getCategoryTone(category: string): SemanticTone {
  const norm = category.trim().toLowerCase();
  if (!norm || norm === "未分类") return TONE_NEUTRAL;
  if (
    norm.includes("告警") ||
    norm === "ops" ||
    norm.includes("事故") ||
    norm.includes("止血") ||
    norm.includes("监控")
  ) {
    return TONE_RED;
  }
  if (norm.includes("git seo")) return TONE_GREEN;
  if (norm.includes("seo") || norm.includes("geo")) return TONE_TEAL;
  if (
    norm.includes("社区") ||
    norm.includes("分发") ||
    norm.includes("marketing") ||
    norm.includes("launch") ||
    norm.includes("增长")
  ) {
    return TONE_PURPLE;
  }
  if (norm.includes("数据") || norm.includes("分析") || norm.includes("posthog")) {
    return TONE_CYAN;
  }
  if (
    norm.includes("产品") ||
    norm.includes("迭代") ||
    norm.includes("研发") ||
    norm.includes("arch")
  ) {
    return TONE_INDIGO;
  }
  if (norm.includes("验收") || norm.includes("review")) return TONE_PINK;
  if (norm.includes("商业") || norm.includes("billing") || norm.includes("变现")) {
    return TONE_ORANGE;
  }
  return HASH_PALETTE[hashString(norm) % HASH_PALETTE.length];
}

/** Distinct brand-aligned color per AI Agent so provenance chips don't clash with active blue. */
export function getAgentTone(agent: AgentKind): SemanticTone {
  switch (agent) {
    case "antigravity":
      return TONE_INDIGO;
    case "claude_code":
      return TONE_ORANGE;
    case "codex":
      return TONE_GREEN;
    case "cursor":
      return TONE_CYAN;
    case "dsh":
      return TONE_TEAL;
    case "opencode":
      return TONE_PURPLE;
  }
}

/** Stable distinct color per repository name so `@project` pills are scannable at a glance. */
export function getProjectTone(repoName: string): SemanticTone {
  const norm = repoName.trim().toLowerCase();
  if (!norm || norm === "通用 / 未归属项目") return TONE_NEUTRAL;
  const projectPalette: SemanticTone[] = [
    TONE_MINT,
    TONE_CYAN,
    TONE_INDIGO,
    TONE_PURPLE,
    TONE_ORANGE,
    TONE_GREEN,
    TONE_PINK,
    TONE_TEAL,
  ];
  return projectPalette[hashString(norm) % projectPalette.length];
}

interface CategoryRule {
  category: string;
  keywords: string[];
}

/**
 * Deterministic, zero-cost local classification rules tailored for OPC workflows.
 * Ordered from most specific (community/Git SEO/SEO/Analytics) to general engineering.
 */
const CATEGORY_RULES: CategoryRule[] = [
  {
    category: "社区分发",
    keywords: [
      "周刊",
      "hellogithub",
      "v2ex",
      "linux.do",
      "即刻",
      "小红书",
      "复盘帖",
      "投稿",
      "发帖",
      "推文",
      "build in public",
      "show hn",
      "hacker news",
      "reddit",
      "product hunt",
      "知乎",
      "公众号",
      "社区分发",
    ],
  },
  {
    category: "Git SEO",
    keywords: [
      "git seo",
      "readme",
      "awesome-",
      "awesome ",
      "提 pr",
      "pull request",
      "github",
      "topics",
      "star",
      "开源自荐",
      "contributing.md",
      "api_relay.md",
    ],
  },
  {
    category: "SEO/GEO",
    keywords: [
      "seo",
      "geo",
      "gsc",
      "search console",
      "bing",
      "sitemap",
      "indexnow",
      "robots.txt",
      "canonical",
      "noindex",
      "导航站",
      "外链",
      "收录",
      "曝光",
      "ctr",
      "json-ld",
      "meta",
      "h1",
      "重抓",
      "编入索引",
    ],
  },
  {
    category: "数据分析",
    keywords: [
      "数据分析",
      "posthog",
      "漏斗",
      "留存",
      "uv",
      "pv",
      "转化",
      "报表",
      "归因",
      "referrer",
      "埋点",
      "掉品",
      "采集",
      "collector",
      "报价刷新",
      "监控",
      "告警",
      "大盘",
    ],
  },
  {
    category: "产品迭代",
    keywords: [
      "产品迭代",
      "worktree",
      "分支",
      "重构",
      "bug",
      "修复",
      "接口",
      "api",
      "发版",
      "上线",
      "部署",
      "单测",
      "测试",
      "验收",
      "prd",
      "迁移",
      "清理",
      "提交",
      "commit",
      "样式",
      "ui",
      "logo",
      "权限",
      "rbac",
      "webhook",
    ],
  },
];

export const CATEGORY_DISPLAY_ORDER = [
  "数据分析",
  "SEO/GEO",
  "Git SEO",
  "社区分发",
  "产品迭代",
  "验收",
];

function escapeRegex(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Match an ASCII/slug keyword safely so short words like "ui" or "pr" don't false-match inside longer English words. */
function containsKeyword(haystack: string, keyword: string): boolean {
  const isPureAsciiWord = /^[a-z0-9._-]+$/i.test(keyword);
  if (isPureAsciiWord && keyword.length <= 4) {
    const re = new RegExp(`(^|[^a-z0-9])${escapeRegex(keyword)}($|[^a-z0-9])`, "i");
    return re.test(haystack);
  }
  return haystack.includes(keyword);
}

/** Infer category purely from text (returns null if no rule hits). */
export function inferCategoryFromText(text: string): string | null {
  const haystack = text.toLowerCase();
  if (!haystack.trim()) return null;

  for (const rule of CATEGORY_RULES) {
    if (rule.keywords.some((kw) => containsKeyword(haystack, kw))) {
      return rule.category;
    }
  }
  return null;
}

/**
 * Resolve the effective category for a TodoItem:
 * 1. Explicit first tag (e.g. `[Git SEO]`, `#ops`) always wins.
 * 2. Otherwise infer from title + notes purely in-memory (zero file mutation).
 */
export function resolveTodoCategory(item: TodoItem): string {
  if (item.tags.length > 0 && item.tags[0].trim()) {
    return item.tags[0].trim();
  }
  const combined = [item.clean_text || item.title, ...(item.notes ?? [])].join(
    " ",
  );
  return inferCategoryFromText(combined) ?? "未分类";
}

/**
 * Resolve the effective project (repo name) for a TodoItem:
 * 1. Explicit `@repo` binding always wins.
 * 2. Otherwise match against known local repo names inside title or sub-notes (longest match first).
 */
export function resolveTodoProject(
  item: TodoItem,
  knownRepos: string[],
): string | null {
  if (item.repo_binding?.repo) {
    return item.repo_binding.repo;
  }
  if (knownRepos.length === 0) return null;

  const combined = [
    item.title,
    item.clean_text,
    ...(item.notes ?? []),
  ]
    .join(" ")
    .toLowerCase();

  // Sort longest repo names first so e.g. `ai-api-relay-benchmark` wins over shorter substrings
  const sorted = [...knownRepos].sort((a, b) => b.length - a.length);
  for (const repo of sorted) {
    const slug = repo.toLowerCase();
    if (!slug) continue;
    const re = new RegExp(
      `(^|[^a-z0-9_-])${escapeRegex(slug)}($|[^a-z0-9_-])`,
      "i",
    );
    if (re.test(combined)) {
      return repo;
    }
  }
  return null;
}

/** Check if user already explicitly wrote a `[tag]` or `#tag` in their quick-add input. */
export function hasExplicitTagSyntax(input: string): boolean {
  const trimmed = input.trim();
  if (/^\[[^\]]+\]/.test(trimmed)) return true;
  return /(^|\s)#[A-Za-z\u4e00-\u9fa5][A-Za-z0-9_\-\u4e00-\u9fa5]*/.test(
    trimmed,
  );
}
