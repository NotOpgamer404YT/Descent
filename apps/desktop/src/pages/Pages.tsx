import { useCallback, useEffect, useState } from "react";
import { Button, Input, Spinner, Text, Textarea } from "@fluentui/react-components";
import { Eye16Regular, EyeOff16Regular } from "@fluentui/react-icons";
import { api, type ActivityEntry, type Conversation, type Message, type ProviderId, type SetupState } from "../lib/api";
import { PROVIDERS, providerName } from "../lib/providers";
import logoUrl from "../assets/logo.png";
import { validateApiKey, validateEndpoint, validateUsername } from "../lib/validation";

const fmt = (s: string) => new Date(s).toLocaleString();

export function HomePage({ state }: { state: SetupState }) {
  return (
    <div className="page">
      <h2>{state.username ? `Hello, ${state.username}` : "Home"}</h2>
      <p className="subtitle">Your computer. Your AI. Your control.</p>
      <div className="grid two">
        <div className="card"><b>AI provider</b><p className="muted">{providerName(state.provider)}{state.model ? ` · ${state.model}` : ""}</p>
          {state.ai_configured ? <span className="pill">Configured</span> : <span className="pill warn">Not configured — open Settings</span>}</div>
        <div className="card"><b>Privacy</b><p className="muted">Profile and history are stored locally in SQLite on this PC. Your API key lives in Windows Credential Manager. No Descent backend is involved.</p></div>
        <div className="card"><b>Getting started</b><p className="muted">Open the Assistant to chat with your configured model, check Activity for recent events, and review past chats in History.</p></div>
        <div className="card"><b>Status</b><p className="muted">Setup {state.setup_completed ? "completed" : "not completed"} · API key {state.has_api_key ? "stored securely" : "not stored"}</p></div>
      </div>
    </div>
  );
}

export function AssistantPage({ state }: { state: SetupState }) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [conversationId, setConversationId] = useState<string | undefined>();
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function send() {
    if (!draft.trim() || busy) return;
    const content = draft.trim(); setDraft(""); setError(null); setBusy(true);
    setMessages((m) => [...m, { id: `tmp-${Date.now()}`, conversation_id: conversationId ?? "", role: "user", content, created_at: new Date().toISOString() }]);
    try {
      const r = await api.sendMessage(content, conversationId);
      setConversationId(r.conversation_id);
      setMessages(await api.listMessages(r.conversation_id));
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  if (!state.ai_configured) {
    return <div className="page"><h2>Assistant</h2><p className="subtitle">AI isn't configured yet.</p>
      <div className="card"><p className="muted">Add your {providerName(state.provider)} API key in Settings to start chatting. Until then, AI features stay unavailable — everything else works locally.</p></div></div>;
  }
  return (
    <div className="page chat">
      <h2>Assistant</h2>
      <p className="subtitle">{providerName(state.provider)} · {state.model}</p>
      <div className="messages card">
        {messages.length === 0 && <p className="muted">Say hello{state.username ? `, ${state.username}` : ""}. Descent addresses you by name automatically.</p>}
        {messages.map((m) => <div key={m.id} className={`bubble ${m.role}`}>{m.content}</div>)}
        {busy && <Spinner size="small" label="Thinking…" />}
      </div>
      {error && <Text className="error">{error}</Text>}
      <div className="composer">
        <Textarea placeholder="Message Descent…" value={draft} onChange={(_, d) => setDraft(d.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); void send(); } }} />
        <Button appearance="primary" disabled={busy || !draft.trim()} onClick={() => void send()}>Send</Button>
      </div>
    </div>
  );
}

export function ActivityPage() {
  const [items, setItems] = useState<ActivityEntry[]>([]);
  const load = useCallback(() => { void api.listActivity().then(setItems).catch(() => setItems([])); }, []);
  useEffect(load, [load]);
  return (
    <div className="page"><h2>Activity</h2><p className="subtitle">Recent events recorded locally on this device.</p>
      <div className="card grid">
        {items.length === 0 && <Text className="muted">No activity yet.</Text>}
        {items.map((a) => <div key={a.id} className="summary-row"><span><b>{a.kind}</b> — {a.detail}</span><span className="muted">{fmt(a.created_at)}</span></div>)}
      </div>
      <p><Button onClick={load}>Refresh</Button></p>
    </div>
  );
}

export function HistoryPage({ onOpen }: { onOpen: (id: string) => void }) {
  const [convs, setConvs] = useState<Conversation[]>([]);
  const [selected, setSelected] = useState<Message[]>([]);
  useEffect(() => { void api.listConversations().then(setConvs).catch(() => setConvs([])); }, []);
  async function open(id: string) { setSelected(await api.listMessages(id)); onOpen(id); }
  return (
    <div className="page"><h2>History</h2><p className="subtitle">Conversations stored locally in SQLite.</p>
      <div className="grid two">
        <div className="card grid">
          {convs.length === 0 && <Text className="muted">No conversations yet — start one in the Assistant.</Text>}
          {convs.map((c) => <Button key={c.id} onClick={() => void open(c.id)}>{c.title || "Untitled"} <span className="muted">{fmt(c.updated_at)}</span></Button>)}
        </div>
        <div className="card messages">
          {selected.length === 0 && <Text className="muted">Select a conversation to view it.</Text>}
          {selected.map((m) => <div key={m.id} className={`bubble ${m.role}`}>{m.content}</div>)}
        </div>
      </div>
    </div>
  );
}

export function ModelsPage({ state, onChange }: { state: SetupState; onChange: (s: SetupState) => void }) {
  const [provider, setProvider] = useState<ProviderId>(state.provider ?? "openai");
  const [model, setModel] = useState(state.model);
  const [endpoint, setEndpoint] = useState(state.endpoint ?? "");
  const [msg, setMsg] = useState<string | null>(null);
  async function save() {
    setMsg(null);
    try {
      const s = await api.saveProvider({ provider, model: model.trim(), endpoint: provider === "custom" ? endpoint.trim() : null, api_key: null });
      // api_key:null means "keep the stored key"; model-only change still validates config shape.
      onChange(s); setMsg("Model configuration saved.");
    } catch (e) { setMsg(String(e)); }
  }
  return (
    <div className="page"><h2>Models</h2><p className="subtitle">Choose the provider and model Descent talks to. Changing the key itself happens in Settings.</p>
      <div className="card">
        {PROVIDERS.map((p) => (
          <div key={p.id} className="summary-row"><span><b>{p.name}</b><div className="muted">{p.description}</div></span>
            <Button appearance={provider === p.id ? "primary" : "secondary"} onClick={() => { setProvider(p.id); setModel(p.defaultModel); setEndpoint(p.defaultEndpoint ?? ""); }}>{provider === p.id ? "Selected" : "Select"}</Button></div>
        ))}
        <label className="flabel">Model identifier</label>
        <Input value={model} onChange={(_, d) => setModel(d.value)} style={{ width: "100%" }} placeholder={PROVIDERS.find((p) => p.id === provider)?.defaultModel} />
        {provider === "custom" && <>
          <label className="flabel">API endpoint</label>
          <Input value={endpoint} onChange={(_, d) => setEndpoint(d.value)} style={{ width: "100%" }} placeholder="https://example.com/v1" />
        </>}
        {msg && <Text className={msg.includes("saved") ? "success" : "error"}>{msg}</Text>}
        <div className="wiz-actions"><span /><Button appearance="primary" onClick={() => void save()}>Save model</Button></div>
      </div>
    </div>
  );
}

export function SettingsPage({ state, onChange, embedded = false }: { state: SetupState; onChange: (s: SetupState) => void; embedded?: boolean }) {
  const [username, setUsername] = useState(state.username);
  const [provider, setProvider] = useState<ProviderId>(state.provider ?? "openai");
  const [model, setModel] = useState(state.model || PROVIDERS[0].defaultModel);
  const [endpoint, setEndpoint] = useState(state.endpoint ?? "");
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  async function saveName() {
    const e = validateUsername(username); if (e) { setErr(e); return; }
    try { onChange(await api.saveUsername(username.trim())); setMsg("Name saved. Descent will use it in future conversations."); setErr(null); }
    catch (e2) { setErr(String(e2)); }
  }
  async function saveKey() {
    setErr(null); setMsg(null);
    const provInfo = PROVIDERS.find((x) => x.id === provider);
    if (provInfo?.local) {
      setBusy(true);
      try {
        const s = await api.saveProvider({ provider, model: model.trim(), endpoint: endpoint.trim() ? endpoint.trim() : null, api_key: null });
        onChange(s); setMsg(`Connected locally to ${provInfo.name}. No API key is used.`);
      } catch (e) { setErr(`Could not reach the local runtime: ${String(e)}`); }
      finally { setBusy(false); }
      return;
    }
    if (provider === "custom") { const e = validateEndpoint(endpoint); if (e) { setErr(e); return; } }
    const k = validateApiKey(apiKey); if (k) { setErr(k); return; }
    setBusy(true);
    try {
      const s = await api.saveProvider({ provider, model: model.trim(), endpoint: provider === "custom" ? endpoint.trim() : null, api_key: apiKey });
      onChange(s); setApiKey(""); setMsg("Connection verified and key stored in Windows Credential Manager.");
    } catch (e) { setErr(`Connection failed: ${String(e)}`); }
    finally { setBusy(false); }
  }
  async function testExisting() {
    setBusy(true); setErr(null); setMsg(null);
    try { const r = await api.testConnection({ provider, model: model.trim(), endpoint: provider === "custom" ? endpoint.trim() : null, api_key: null }); setMsg(`${r.message} (${r.latency_ms} ms)`); }
    catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }
  async function removeKey() {
    try { onChange(await api.deleteApiKey(provider)); setMsg("Stored API key removed from Windows Credential Manager."); } catch (e) { setErr(String(e)); }
  }

  return (
    <div className={embedded ? "" : "page"}>{!embedded && <><h2>Settings</h2><p className="subtitle">Everything here is stored locally on this PC.</p></>}
      <div className="grid">
        <div className="card">
          <b>Your name</b>
          <label className="flabel">What Descent calls you</label>
          <Input value={username} onChange={(_, d) => setUsername(d.value)} style={{ width: "100%" }} />
          <div className="wiz-actions"><span /><Button appearance="primary" onClick={() => void saveName()}>Save name</Button></div>
        </div>
        <div className="card">
          <b>AI provider &amp; API key</b>
          <p className="muted">Current: {providerName(state.provider)}{state.has_api_key ? " — key stored securely" : " — no key stored"}. Saved keys are never displayed.</p>
          <label className="flabel">Provider</label>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            {PROVIDERS.map((p) => <Button key={p.id} appearance={provider === p.id ? "primary" : "secondary"} onClick={() => { setProvider(p.id); setModel(p.defaultModel); setEndpoint(p.defaultEndpoint ?? ""); }}>{p.name}</Button>)}
          </div>
          <label className="flabel">Model</label>
          <Input value={model} onChange={(_, d) => setModel(d.value)} style={{ width: "100%" }} />
          {(provider === "custom" || PROVIDERS.find((x) => x.id === provider)?.local) && <>
            <label className="flabel">API endpoint</label>
            <Input value={endpoint} onChange={(_, d) => setEndpoint(d.value)} style={{ width: "100%" }} placeholder={PROVIDERS.find((x) => x.id === provider)?.defaultEndpoint ?? "https://example.com/v1"} />
          </>}
          <label className="flabel">Replace API key</label>
          <Input type={showKey ? "text" : "password"} value={apiKey} onChange={(_, d) => setApiKey(d.value)} style={{ width: "100%" }} placeholder="Paste a new key to replace the stored one"
            contentAfter={<Button appearance="transparent" size="small" icon={showKey ? <EyeOff16Regular /> : <Eye16Regular />} onClick={() => setShowKey(!showKey)}>{showKey ? "Hide" : "Show"}</Button>} />
          {msg && <Text className="success">{msg}</Text>}{err && <Text className="error">{err}</Text>}
          <div className="wiz-actions">
            <Button disabled={!state.has_api_key} onClick={() => void removeKey()}>Delete stored key</Button>
            <span style={{ display: "flex", gap: 8 }}>
              <Button disabled={busy || !state.has_api_key} onClick={() => void testExisting()}>Test stored key</Button>
              <Button appearance="primary" disabled={busy || !apiKey} onClick={() => void saveKey()}>{busy ? <Spinner size="tiny" /> : "Verify & save key"}</Button>
            </span>
          </div>
        </div>
      </div>
    </div>
  );
}

export function AboutPage() {
  return (
    <div className="page"><h2>About Descent</h2><p className="subtitle">Your computer. Your AI. Your control.</p>
      <div className="card">
        <img src={logoUrl} alt="Descent logo" style={{ width: 72, height: 72 }} />
        <p><b>Descent 0.3.0</b> — an open-source AI desktop agent for Windows 10/11 (x86_64).</p>
        <p className="muted">Descent is a standalone application: no Descent backend, account, or subscription.
          It connects directly from your PC to the AI provider you configure, using your own API key.
          Your profile, settings and history are stored locally; API keys are kept in Windows Credential Manager.</p>
        <p className="muted">License: Apache-2.0 · Built with Rust, Tauri 2, React, TypeScript and Microsoft Fluent UI.</p>
      </div>
    </div>
  );
}
