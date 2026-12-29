import { useCallback, useEffect, useState } from "react";
import { Button, Input, Spinner, Text } from "@fluentui/react-components";
import type { SetupState } from "../lib/api";
import { PROVIDERS } from "../lib/providers";
import { agent, connectionTest, localModels, type ConnectionTestResult, type DiscoveredModel, type ModelConfigRecord } from "../lib/phase1";

export default function ModelsPageV2({ state, onChange }: { state: SetupState; onChange: (s: SetupState) => void }) {
  const [provider, setProvider] = useState(state.provider ?? "ollama");
  const [endpoint, setEndpoint] = useState(state.endpoint ?? PROVIDERS.find((p) => p.id === (state.provider ?? "ollama"))?.defaultEndpoint ?? "");
  const [model, setModel] = useState(state.model);
  const [found, setFound] = useState<DiscoveredModel[]>([]);
  const [configs, setConfigs] = useState<ModelConfigRecord[]>([]);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const info = PROVIDERS.find((p) => p.id === provider)!;

  const loadConfigs = useCallback(() => { void localModels.listConfigs().then(setConfigs).catch(() => setConfigs([])); }, []);
  useEffect(loadConfigs, [loadConfigs]);

  function pick(id: typeof provider) {
    setProvider(id); setFound([]); setStatus(null); setError(null);
    const p = PROVIDERS.find((x) => x.id === id)!;
    setModel(p.defaultModel);
    setEndpoint(p.defaultEndpoint ?? "");
  }

  async function discover() {
    setBusy(true); setError(null); setStatus(null);
    try {
      const models = await localModels.discover(provider, endpoint.trim() ? endpoint.trim() : null, model || null);
      setFound(models);
      setStatus(models.length ? `Found ${models.length} model(s) on ${info.name}.` : "The runtime responded but reported no models. Load/download a model in the runtime first — Descent never downloads models for you.");
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function select(m: DiscoveredModel) {
    setBusy(true); setError(null);
    try {
      const s = await localModels.saveSelection(
        { provider, model: m.id, endpoint: endpoint.trim() ? endpoint.trim() : null, api_key: null },
        m.vision_detected, m.tool_calling_detected,
      ) as SetupState;
      onChange(s); setModel(m.id); loadConfigs();
      setStatus(`Now using ${m.id} on ${info.name} (${m.local ? "local — prompts stay on this PC" : "cloud"}).`);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  const [testResult, setTestResult] = useState<ConnectionTestResult | null>(null);
  const [testing, setTesting] = useState(false);
  async function runTest() {
    setTesting(true); setTestResult(null); setError(null);
    try {
      const r = await connectionTest(provider, endpoint.trim() ? endpoint.trim() : (info.defaultEndpoint ?? ""), model);
      setTestResult(r);
    } catch (e) { setError(String(e)); }
    finally { setTesting(false); }
  }

  async function saveManual() {
    if (!model.trim()) { setError("Enter or discover a model identifier first."); return; }
    await select({ id: model.trim(), provider, local: info.local, context_window: null, vision_detected: false, tool_calling_detected: false, streaming: true });
  }

  return (
    <div className="page">
      <h2>Models</h2>
      <p className="subtitle">Local and cloud models in one place. Descent uses exactly the provider shown here — it never silently falls back from local to cloud.</p>
      <div className="card" style={{ marginBottom: 14 }}>
        <b>Currently in use</b>
        <div className="summary-row"><span>{info.name === (PROVIDERS.find((p) => p.id === state.provider)?.name ?? "") ? "" : ""}{PROVIDERS.find((p) => p.id === state.provider)?.name ?? "None"} · {state.model || "—"}</span>
          <span className="pill">{state.is_local ? "LOCAL · on this PC" : state.provider ? "CLOUD" : "not configured"}</span></div>
        <p className="muted">{state.is_local ? "Prompts and screenshots stay on this machine unless a tool sends them somewhere you approved." : "Requests go directly from this PC to your provider with your key."}</p>
      </div>

      <div className="grid two">
        {PROVIDERS.map((p) => (
          <button key={p.id} className={`card provider-card ${provider === p.id ? "sel" : ""}`} onClick={() => pick(p.id)}>
            <span><b>{p.name}</b> <span className="pill">{p.local ? "LOCAL" : "CLOUD"}</span><div className="muted">{p.description}</div></span>
          </button>
        ))}
      </div>

      <div className="card" style={{ marginTop: 14 }}>
        <label className="flabel">Endpoint</label>
        <Input value={endpoint} onChange={(_, d) => setEndpoint(d.value)} style={{ width: "100%" }} placeholder={info.defaultEndpoint ?? "https://…/v1"} />
        <label className="flabel">Model identifier</label>
        <Input value={model} onChange={(_, d) => setModel(d.value)} style={{ width: "100%" }} placeholder={info.defaultModel || "Discover or type the model id"} />
        {status && <Text className="success">{status}</Text>}{error && <Text className="error">{error}</Text>}
        <div className="wiz-actions">
          <Button onClick={() => void discover()} disabled={busy}>{busy ? <Spinner size="tiny" /> : "Discover models"}</Button>
          <Button onClick={() => void runTest()} disabled={testing}>{testing ? <Spinner size="tiny" /> : "Test connection"}</Button>
          <Button appearance="primary" onClick={() => void saveManual()} disabled={busy || !model.trim()}>Use this model</Button>
        </div>
        {testResult && (
          <div className="card" style={{ marginTop: 12 }} aria-label="Connection test result">
            <b>Connection test — {info.name}</b>
            <div className="summary-row"><span>Server</span><span className="pill">{testResult.reachable ? "reachable" : "not reachable"}</span></div>
            <div className="summary-row"><span>Endpoint</span><span>{testResult.endpoint || "—"}</span></div>
            <div className="summary-row"><span>Selected model</span><span>{model || "—"} {testResult.model_available === true ? "· available" : testResult.model_available === false ? "· NOT available" : ""}</span></div>
            {testResult.latency_ms != null && <div className="summary-row"><span>Latency</span><span>{testResult.latency_ms} ms</span></div>}
            {testResult.error_kind && <div className="summary-row"><span>Error type</span><span>{testResult.error_kind}</span></div>}
            <p className={testResult.reachable && testResult.model_available !== false ? "success" : "error"}>{testResult.detail}</p>
            {testResult.troubleshooting && <p className="muted"><b>How to fix:</b> {testResult.troubleshooting}</p>}
            <p className="muted">Local runtimes run on your PC. Descent never falls back to a cloud provider when a local one fails.</p>
          </div>
        )}
        {found.length > 0 && (
          <div className="grid" style={{ marginTop: 12 }}>
            {found.map((m) => (
              <div key={m.id} className="summary-row">
                <span><b>{m.id}</b> <span className="pill">{m.local ? "LOCAL" : "CLOUD"}</span>{" "}
                  {m.vision_detected && <span className="pill">vision (detected)</span>}{" "}
                  {m.tool_calling_detected && <span className="pill">tools (detected)</span>}{" "}
                  <span className="pill">streaming</span></span>
                <Button size="small" appearance={state.model === m.id && state.provider === provider ? "primary" : "secondary"} onClick={() => void select(m)}>
                  {state.model === m.id && state.provider === provider ? "In use" : "Use"}
                </Button>
              </div>
            ))}
            <p className="muted">Capability chips are detected from model names/families where the runtime doesn't report them — treat “vision/tools” as a hint, not a guarantee. Context window is shown only when a runtime reports it.</p>
          </div>
        )}
      </div>

      {configs.length > 0 && (
        <div className="card" style={{ marginTop: 14 }}>
          <b>Saved configurations</b>
          {configs.map((c) => (
            <div key={c.id} className="summary-row"><span>{c.provider} · {c.model}</span>
              <span>{c.is_local ? <span className="pill">LOCAL</span> : <span className="pill">CLOUD</span>}{c.is_default && <span className="pill"> default</span>}</span></div>
          ))}
        </div>
      )}
      <div className="card" style={{ marginTop: 14 }}>
        <b>Local runtime checklist</b>
        <p className="muted">Ollama: install from ollama.com, run <code>ollama pull Qwen2.5:7b</code>, keep Ollama running. LM Studio: load a model and start its local server (port 1234). llama.cpp: start <code>llama-server -m your-model.gguf</code> (port 8080). Descent detects and uses them — it never downloads model weights itself. Qwen 2.5/3 instruct models work well for chat and agent tool plans; *-VL variants add vision.</p>
      </div>
    </div>
  );
}
