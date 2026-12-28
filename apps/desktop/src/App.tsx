import { useEffect, useState } from "react";
import { Button, FluentProvider, Spinner, webDarkTheme } from "@fluentui/react-components";
import {
  Home24Regular, Chat24Regular, History24Regular, Pulse24Regular,
  Settings24Regular, Cube24Regular, Info24Regular,
} from "@fluentui/react-icons";
import { api, type SetupState } from "./lib/api";
import Wizard from "./components/Wizard";
import { AboutPage, ActivityPage, AssistantPage, HistoryPage, HomePage, ModelsPage, SettingsPage } from "./pages/Pages";

type Page = "home" | "assistant" | "activity" | "history" | "settings" | "models" | "about";
const NAV: { id: Page; label: string; icon: JSX.Element }[] = [
  { id: "home", label: "Home", icon: <Home24Regular /> },
  { id: "assistant", label: "Assistant", icon: <Chat24Regular /> },
  { id: "activity", label: "Activity", icon: <Pulse24Regular /> },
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

  return (
    <FluentProvider theme={webDarkTheme} style={{ height: "100%" }}>
      {!state && !loadError && <div className="wizard-wrap"><Spinner label="Starting Descent…" /></div>}
      {loadError && <div className="wizard-wrap"><div className="wizard"><h2>Descent couldn't start</h2><p className="lead">{loadError}</p></div></div>}
      {state && !state.setup_completed && <Wizard initial={state} onDone={setState} />}
      {state && state.setup_completed && (
        <div className="app-shell">
          <aside className="sidebar">
            <div className="brand"><div className="brand-mark">↓</div><div><h1>Descent</h1><p>{state.username ? `Signed in locally as ${state.username}` : "Local profile"}</p></div></div>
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
            {page === "assistant" && <AssistantPage state={state} />}
            {page === "activity" && <ActivityPage />}
            {page === "history" && <HistoryPage onOpen={() => setPage("history")} />}
            {page === "models" && <ModelsPage state={state} onChange={setState} />}
            {page === "settings" && <SettingsPage state={state} onChange={setState} />}
            {page === "about" && <AboutPage />}
          </main>
        </div>
      )}
    </FluentProvider>
  );
}
