#!/usr/bin/env node
/**
 * Sync the Ping4U open-source family table inside README.md and README_EN.md / README.en.md
 * between `<!-- PING4U-FAMILY:START -->` and `<!-- PING4U-FAMILY:END -->`.
 *
 * Usage:
 *   node scripts/sync-family.mjs --local --repo aczure-ops/pingtodo
 *   FAMILY_MANIFEST_URL=https://raw.githubusercontent.com/aczure-ops/pingtodo/main/data/open-source-family.json \
 *     node scripts/sync-family.mjs --repo l0vest0rm/ping4u
 */

import fs from "node:fs";
import path from "node:path";

const START_MARKER = "<!-- PING4U-FAMILY:START -->";
const END_MARKER = "<!-- PING4U-FAMILY:END -->";
const DEFAULT_MANIFEST_URL =
  "https://raw.githubusercontent.com/aczure-ops/pingtodo/main/data/open-source-family.json";

function parseArgs(argv) {
  const opts = {
    local: false,
    manifestPath: path.resolve(process.cwd(), "data/open-source-family.json"),
    manifestUrl: process.env.FAMILY_MANIFEST_URL || DEFAULT_MANIFEST_URL,
    currentRepo: (process.env.GITHUB_REPOSITORY || "").trim().toLowerCase(),
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--local") opts.local = true;
    else if (arg === "--manifest" && argv[i + 1]) {
      opts.local = true;
      opts.manifestPath = path.resolve(argv[++i]);
    } else if (arg === "--url" && argv[i + 1]) {
      opts.manifestUrl = argv[++i];
    } else if (arg === "--repo" && argv[i + 1]) {
      opts.currentRepo = argv[++i].trim().toLowerCase();
    }
  }
  return opts;
}

async function loadManifest(opts) {
  if (opts.local && fs.existsSync(opts.manifestPath)) {
    return JSON.parse(fs.readFileSync(opts.manifestPath, "utf8"));
  }
  const res = await fetch(opts.manifestUrl);
  if (!res.ok) {
    throw new Error(`Failed to fetch ${opts.manifestUrl}: HTTP ${res.status}`);
  }
  return res.json();
}

function renderTable(manifest, lang, currentRepo) {
  const isZh = lang === "zh";
  const header = isZh
    ? "| 项目 | 定位 | 仓库 / 入口 |\n| :--- | :--- | :--- |"
    : "| Project | Focus | Links |\n| :--- | :--- | :--- |";

  const rows = (manifest.projects || []).map((proj) => {
    const isCurrent =
      currentRepo && proj.repo && proj.repo.toLowerCase() === currentRepo;
    const baseDesc = isZh ? proj.summary_zh : proj.summary_en;
    const suffix = isCurrent
      ? isZh
        ? "（本仓库）"
        : " (this repo)"
      : "";

    let linkCell = "";
    if (proj.status === "coming_soon" || !proj.url) {
      linkCell = isZh ? "`即将开源`" : "`Coming Soon`";
    } else {
      const parts = [`[${proj.repo || proj.name}](${proj.url})`];
      if (proj.site) {
        parts.push(`[${proj.site_label || proj.site}](${proj.site})`);
      }
      linkCell = parts.join(" · ");
    }

    return `| **${proj.name}** | ${baseDesc}${suffix} | ${linkCell} |`;
  });

  return `${START_MARKER}\n${header}\n${rows.join("\n")}\n${END_MARKER}`;
}

function updateReadme(filePath, renderedBlock) {
  if (!fs.existsSync(filePath)) return false;
  const original = fs.readFileSync(filePath, "utf8");
  const startIdx = original.indexOf(START_MARKER);
  const endIdx = original.indexOf(END_MARKER);
  if (startIdx === -1 || endIdx === -1 || endIdx < startIdx) {
    return false;
  }
  const updated =
    original.slice(0, startIdx) +
    renderedBlock +
    original.slice(endIdx + END_MARKER.length);
  if (updated === original) return false;
  fs.writeFileSync(filePath, updated, "utf8");
  return true;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const manifest = await loadManifest(opts);

  const targets = [
    { file: "README.md", lang: "zh" },
    { file: "README_EN.md", lang: "en" },
    { file: "README.en.md", lang: "en" },
  ];

  const changed = [];
  for (const t of targets) {
    const abs = path.resolve(process.cwd(), t.file);
    const block = renderTable(manifest, t.lang, opts.currentRepo);
    if (updateReadme(abs, block)) {
      changed.push(t.file);
    }
  }

  console.log(
    changed.length > 0
      ? `Updated Ping4U family table in: ${changed.join(", ")}`
      : "Ping4U family table is already up to date.",
  );
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
