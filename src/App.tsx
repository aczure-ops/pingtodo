import { useEffect, useState } from "react";
import { CheckCircle2, X } from "lucide-react";
import { CarryoverModal } from "./components/CarryoverModal";
import { OnboardingWizard } from "./components/OnboardingWizard";
import { ProgressDrawer } from "./components/ProgressDrawer";
import { SettingsModal, type SettingsTab } from "./components/SettingsModal";
import { ShipLogDrawer } from "./components/ShipLogDrawer";
import { useSidecarStore } from "./hooks/useSidecarStore";
import type { RepoWorktreeStatus, TodoItem } from "./types";
import { MainCockpit } from "./views/MainCockpit";
import { TrayPopover } from "./views/TrayPopover";

type WindowMode = "popover" | "cockpit";

function resolveWindowMode(): WindowMode {
  if (typeof window === "undefined") return "cockpit";
  if (window.location.hash === "#popover") return "popover";
  if (window.location.hash === "#cockpit") return "cockpit";
  // In Tauri without hash, default to popover; in browser preview, default to cockpit
  return "__TAURI_INTERNALS__" in window ? "popover" : "cockpit";
}

export default function App() {
  const [mode, setMode] = useState<WindowMode>(resolveWindowMode);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("general");
  const [shipLogOpen, setShipLogOpen] = useState(false);
  const [progressWorktreePath, setProgressWorktreePath] = useState<
    string | null
  >(null);
  const [triageQueue, setTriageQueue] = useState<TodoItem[]>([]);

  const store = useSidecarStore();

  const activeProgressWorktree: RepoWorktreeStatus | null = progressWorktreePath
    ? (store.snapshot.worktrees.find(
        (w) => w.worktree_path === progressWorktreePath,
      ) ?? null)
    : null;

  const openSettingsTab = (tab: SettingsTab) => {
    // Never squeeze full Settings modal inside the tiny 420x640 tray popover
    if (mode === "popover") {
      void store.openCockpitWindow();
      return;
    }
    setSettingsTab(tab);
    setSettingsOpen(true);
  };

  useEffect(() => {
    const onHashChange = () => setMode(resolveWindowMode());
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, []);

  return (
    <>
      {mode === "cockpit" ? (
        <MainCockpit
          store={store}
          onOpenSettings={() => openSettingsTab("general")}
          onOpenAgentConnect={() => openSettingsTab("agents")}
          onOpenShipLog={() => setShipLogOpen(true)}
          onOpenTriage={(items) => setTriageQueue(items)}
          onOpenProgress={(wt) => setProgressWorktreePath(wt.worktree_path)}
        />
      ) : (
        <TrayPopover
          store={store}
          onOpenSettings={() => void store.openCockpitWindow()}
          onOpenTriage={() => void store.openCockpitWindow()}
          onOpenProgress={() => void store.openCockpitWindow()}
        />
      )}

      {/* Full Modals & Drawers ONLY render in the spacious resizable MainCockpit window */}
      {mode === "cockpit" && (
        <>
          {triageQueue.length > 0 && (
            <CarryoverModal
              items={triageQueue}
              onResolve={async (item, decision) => {
                await store.resolveCarryover(item, decision);
                setTriageQueue((prev) => prev.filter((t) => t.id !== item.id));
              }}
              onClose={() => setTriageQueue([])}
            />
          )}

          <ShipLogDrawer
            open={shipLogOpen}
            date={store.snapshot.todo_doc.date}
            dayRolloverHour={store.config.day_rollover_hour}
            todoDoc={store.snapshot.todo_doc}
            onGenerate={store.generateShipLog}
            onClose={() => setShipLogOpen(false)}
          />

          <ProgressDrawer
            open={activeProgressWorktree !== null}
            worktree={activeProgressWorktree}
            activeSessions={store.snapshot.active_sessions ?? []}
            agentConnectors={store.agentConnectors}
            preferredOpenTarget={store.config.preferred_open_target ?? null}
            onFetchProgress={store.getWorktreeProgress}
            onOpenExternal={(target, path) =>
              void store.openExternal(target, path)
            }
            onClose={() => setProgressWorktreePath(null)}
          />

          <SettingsModal
            open={settingsOpen}
            initialTab={settingsTab}
            config={store.config}
            lanStatus={store.lanStatus}
            agentConnectors={store.agentConnectors}
            onSaveConfig={store.updateConfig}
            onToggleLan={store.toggleLanServer}
            onRefreshAgents={store.refreshAgentConnectors}
            onConnectAgent={store.connectAgent}
            onDisconnectAgent={store.disconnectAgent}
            onOpenOnboarding={() => store.setShowOnboarding(true)}
            onClose={() => setSettingsOpen(false)}
          />

          <OnboardingWizard
            open={store.showOnboarding}
            config={store.config}
            envReport={store.envReport}
            agentConnectors={store.agentConnectors}
            onUpdateConfig={store.updateConfig}
            onRunEnvSelfCheck={store.runEnvSelfCheck}
            onDiscoverLocalPaths={store.discoverLocalPaths}
            onRefreshAgents={store.refreshAgentConnectors}
            onConnectAgent={store.connectAgent}
            onDisconnectAgent={store.disconnectAgent}
            onClose={() => store.setShowOnboarding(false)}
          />
        </>
      )}

      {/* Crisp 2.5s Handoff Result Toast across both MainCockpit & TrayPopover */}
      {store.handoffToast && (
        <div
          className={`fixed z-[60] left-1/2 -translate-x-1/2 pointer-events-auto ${
            mode === "popover" ? "bottom-14 max-w-[380px]" : "bottom-5 max-w-[520px]"
          } w-max px-2`}
        >
          <div
            style={{
              backgroundColor: "var(--mac-toolbar-bg)",
              color: "var(--mac-label)",
              boxShadow:
                "inset 0 0.5px 0 var(--mac-specular), 0 0 0 0.5px var(--mac-separator-strong), 0 10px 28px rgba(0,0,0,0.32)",
            }}
            className="backdrop-blur-xl flex items-center gap-2 rounded-full px-3.5 py-2 text-[12px] font-medium"
          >
            <CheckCircle2
              className="h-3.5 w-3.5 shrink-0"
              style={{ color: "var(--mac-green)" }}
            />
            <span className="truncate">{store.handoffToast.message}</span>
            <button
              type="button"
              onClick={store.dismissHandoffToast}
              className="rounded-full p-0.5 opacity-65 hover:opacity-100 cursor-pointer"
              title="关闭提示"
            >
              <X className="h-3 w-3" />
            </button>
          </div>
        </div>
      )}
    </>
  );
}
