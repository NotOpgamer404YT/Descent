import { useEffect, useState } from "react";
import { Button, FluentProvider, Spinner, webDarkTheme } from "@fluentui/react-components";
import {
  Home24Regular, Chat24Regular, History24Regular, Desktop24Regular,
  Settings24Regular, Cube24Regular, Info24Regular, TaskListLtr24Regular,
} from "@fluentui/react-icons";
import { api, type SetupState } from "./lib/api";
import Wizard from "./components/Wizard";
import { AboutPage, HistoryPage, HomePage, SettingsPage } from "./pages/Pages";
import ModelsPageV2 from "./pages/ModelsPageV2";
import logoUrl from "./assets/logo.png";
import { AssistantPageV2, ComputerPage, FloatingAssistant, TasksPage, VoicePermissionsSettings } from "./pages/Phase1Pages";

type Page = "home" | "assistant" | "computer" | "tasks" | "history" | "settings" | "models" | "about";
const NAV: { id: Page; label: string; icon: JSX.Element }[] = [
  { id: "home", label: "Home", icon: <Home24Regular /> },
  { id: "assistant", label: "Assistant", icon: <Chat24Regular /> },
  { id: "computer", label: "Computer", icon: <Desktop24Regular /> },
  { id: "tasks", label: "Tasks", icon: <TaskListLtr24Regular /> },
  { id: "history", label: "History", icon: <History24Regular /> },
  { id: "models", label: "Models", icon: <Cube24Regular /> },
  { id: "settings", label: "Settings", icon: <Settings24Regular /> },
  { id: "about", label: "About", icon: <Info24Regular /> },
];

export default function App() {
  const [state, setState] = useState<SetupState | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [page, setPage] = useState<Page>("home");

  useEffect(() => {
    api.getSetupState().then(setState).catch((e) => setLoadError(String(e)));
  }, []);

  const isFloating = new URLSearchParams(window.location.search).get("window") === "floating";
  if (isFloating && state) {
    return (
      <FluentProvider theme={webDarkTheme} style={{ height: "100%" }}>
        <FloatingAssistant state={state} />
      </FluentProvider>
    );
  }

  return (
    <FluentProvider theme={webDarkTheme} style={{ height: "100%" }}>
      {!state && !loadError && <div className="wizard-wrap"><div className="loading-brand"><img src={logoUrl} alt="Descent logo" /><Spinner label="Starting Descent…" /></div></div>}
      {loadError && <div className="wizard-wrap"><div className="wizard"><h2>Descent couldn't start</h2><p className="lead">{loadError}</p></div></div>}
      {state && !state.setup_completed && <Wizard initial={state} onDone={setState} />}
      {state && state.setup_completed && (
        <div className="app-shell">
          <aside className="sidebar">
            <div className="brand"><img className="brand-logo" src={logoUrl} alt="Descent logo" /><div><h1>Descent</h1><p>{state.username ? `Signed in locally as ${state.username}` : "Local profile"}</p></div></div>
            {NAV.map((n) => (
              <Button key={n.id} appearance="subtle" icon={n.icon}
                className={`nav-btn ${page === n.id ? "active" : ""}`} onClick={() => setPage(n.id)}>
                {n.label}
              </Button>
            ))}
            <footer>
              {state.ai_configured ? "AI connected with your own key." : "AI not configured — open Settings."}<br />
              No Descent account. No Descent backend.
            </footer>
          </aside>
          <main className="main">
            {page === "home" && <HomePage state={state} />}
            {page === "assistant" && <AssistantPageV2 state={state} />}
            {page === "computer" && <ComputerPage />}
            {page === "tasks" && <TasksPage />}
            {page === "history" && <HistoryPage onOpen={() => setPage("history")} />}
            {page === "models" && <ModelsPageV2 state={state} onChange={setState} />}
            {page === "settings" && (
              <div className="page"><h2>Settings</h2><p className="subtitle">Everything here is stored locally on this PC.</p>
                <div className="grid">
                  <SettingsPage state={state} onChange={setState} embedded />
                  <VoicePermissionsSettings state={state} />
                </div>
              </div>
            )}
            {page === "about" && <AboutPage />}
          </main>
        </div>
      )}
    </FluentProvider>
  );
}
