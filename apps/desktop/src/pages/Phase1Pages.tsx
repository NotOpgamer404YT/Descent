import { useCallback, useEffect, useRef, useState } from "react";
import { Button, Input, Select, Spinner, Switch, Text, Textarea } from "@fluentui/react-components";
import { Mic24Regular, MicOff24Regular, Stop24Regular, Play24Regular, Pause24Regular } from "@fluentui/react-icons";
import { api, type Message, type SetupState } from "../lib/api";
import { providerName } from "../lib/providers";
import {
  agent, localModels, onAgentEvent, sendMessageStream,
  type AgentEvent, type AgentTaskRecord, type ComputerInfo, type ToolExecutionRecord, type VoicePreferences,
} from "../lib/phase1";

interface Approval { task_id: string; step: number; tool: string; reason: string; args: unknown; }

function useApprovals() {
  const [approvals, setApprovals] = useState<Approval[]>([]);
  useEffect(() => {
    let un: (() => void) | undefined;
    void onAgentEvent((e: AgentEvent) => {
      if (e.type === "approval_needed") setApprovals((a) => [...a.filter((x) => x.task_id !== e.task_id), e]);
      if (e.type === "task_updated" && ["completed", "failed", "cancelled"].includes((e.task as { status: string }).status)) {
        setApprovals((a) => a.filter((x) => x.task_id !== (e.task as { id: string }).id));
      }
    }).then((f) => { un = f; });
    return () => un?.();
  }, []);
  async function resolve(a: Approval, ok: boolean) {
    setApprovals((x) => x.filter((y) => y !== a));
    try { await agent.resolveApproval(a.task_id, ok); } catch { /* task timed out */ }
  }
  return { approvals, resolve };
}

export function ApprovalCards({ approvals, resolve }: { approvals: Approval[]; resolve: (a: Approval, ok: boolean) => void }) {
  if (!approvals.length) return null;
  return (
    <div className="grid">
      {approvals.map((a) => (
        <div key={`${a.task_id}-${a.step}`} className="card" style={{ borderColor: "#8a6d1f" }}>
          <b>⚠ Approval needed — {a.tool}</b>
          <p className="muted">{a.reason}</p>
          <pre className="codeblock">{JSON.stringify(a.args, null, 2)}</pre>
          <p className="muted">Review exactly what will happen. Nothing runs until you approve.</p>
          <div style={{ display: "flex", gap: 8 }}>
            <Button appearance="primary" onClick={() => resolve(a, true)}>Approve</Button>
            <Button onClick={() => resolve(a, false)}>Deny &amp; stop task</Button>
          </div>
        </div>
      ))}
    </div>
  );
}

type Mode = "chat" | "agent";

export function AssistantPageV2({ state }: { state: SetupState }) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [conversationId, setConversationId] = useState<string | undefined>();
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [listening, setListening] = useState(false);
  const [mode, setMode] = useState<Mode>("agent");
  const [liveTask, setLiveTask] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { approvals, resolve } = useApprovals();
  const streamRef = useRef<string>("");

  useEffect(() => {
    let un: (() => void) | undefined;
    void onAgentEvent((e) => {
      if (e.type === "task_updated") {
        const t = e.task as unknown as AgentTaskRecord;
        setLiveTask(`${t.instruction} — ${t.status}${t.error ? `: ${t.error}` : ""}`);
        if (["completed", "failed", "cancelled"].includes(t.status)) setBusy(false);
      }
      if (e.type === "step_started") setLiveTask(`Running ${e.tool}…`);
      if (e.type === "step_finished") setLiveTask(`${e.tool}: ${e.success ? (e.verified ? "done (verified)" : "done (unverified)") : "failed"} — ${e.detail}`);
    }).then((f) => { un = f; });
    return () => un?.();
  }, []);

  async function send() {
    const content = draft.trim();
    if (!content || busy) return;
    setDraft(""); setError(null);
    setMessages((m) => [...m, { id: `u-${Date.now()}`, conversation_id: conversationId ?? "", role: "user", content, created_at: new Date().toISOString() }]);
    if (mode === "agent") {
      setBusy(true); setLiveTask("Planning…");
      try { await agent.runInstruction(content); }
      catch (e) { setError(String(e)); setBusy(false); }
      return;
    }
    setBusy(true); streamRef.current = "";
    const tmpId = `a-${Date.now()}`;
    setMessages((m) => [...m, { id: tmpId, conversation_id: conversationId ?? "", role: "assistant", content: "", created_at: new Date().toISOString() }]);
    try {
      const r = await sendMessageStream(content, conversationId, (tok) => {
        streamRef.current += tok;
        const cur = streamRef.current;
        setMessages((m) => m.map((x) => (x.id === tmpId ? { ...x, content: cur } : x)));
      });
      setConversationId(r.conversation_id);
      setMessages(await api.listMessages(r.conversation_id).catch(() => messages));
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function toggleMic() {
    setError(null);
    if (!listening) {
      try { await agent.voiceStart(); setListening(true); } catch (e) { setError(`Microphone: ${String(e)}`); }
    } else {
      setListening(false);
      try {
        const text = await agent.voiceStopTranscribe();
        setDraft(text);
      } catch (e) { setError(`Voice: ${String(e)}`); }
    }
  }

  return (
    <div className="page chat">
      <h2>Assistant</h2>
      <p className="subtitle">
        <span className="pill" style={{ marginRight: 8 }}>{state.is_local ? `LOCAL · ${providerName(state.provider)} · ${state.model}` : `CLOUD · ${providerName(state.provider)} · ${state.model}`}</span>
        {mode === "agent" ? "Agent mode: Descent plans and performs actions on this PC, asking before anything consequential." : `Chat mode: streaming from ${providerName(state.provider)}.`}
        {listening && <span className="pill warn" style={{ marginLeft: 10 }}>● Listening… tap the mic again to stop</span>}
      </p>
      <div style={{ display: "flex", gap: 8 }}>
        <Button appearance={mode === "agent" ? "primary" : "secondary"} onClick={() => setMode("agent")}>Do things (agent)</Button>
        <Button appearance={mode === "chat" ? "primary" : "secondary"} onClick={() => setMode("chat")}>Just chat</Button>
        <Button appearance="secondary" disabled={!busy} icon={<Stop24Regular />} onClick={() => void agent.emergencyStop().catch(() => {})}>Stop</Button>
        <Button appearance="subtle" onClick={() => void agent.speak("Hello " + (state.username || "there") + ".").catch((e) => setError(String(e)))}>🔊 Speak test</Button>
        <Button appearance="subtle" onClick={() => void agent.stopSpeech().catch(() => {})}>Stop speech</Button>
      </div>
      {liveTask && <div className="card"><b>Task</b><div className="muted">{liveTask}</div></div>}
      <ApprovalCards approvals={approvals} resolve={(a, ok) => void resolve(a, ok)} />
      <div className="messages card">
        {messages.length === 0 && <p className="muted">Try: “open notepad”, “open Instagram”, or “take a screenshot and tell me what's on screen”. In chat mode I'll just talk.</p>}
        {messages.map((m) => <div key={m.id} className={`bubble ${m.role}`}>{m.content}</div>)}
        {busy && mode === "chat" && <Spinner size="small" label="Streaming…" />}
      </div>
      {error && <Text className="error">{error}</Text>}
      <div className="composer">
        <Button appearance={listening ? "primary" : "secondary"} icon={listening ? <MicOff24Regular /> : <Mic24Regular />} onClick={() => void toggleMic()}>{listening ? "Stop & transcribe" : "Push-to-talk"}</Button>
        <Textarea placeholder={mode === "agent" ? "Tell Descent what to do…" : "Message Descent…"} value={draft}
          onChange={(_, d) => setDraft(d.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); void send(); } }} />
        <Button appearance="primary" disabled={busy || !draft.trim()} onClick={() => void send()}>Send</Button>
      </div>
    </div>
  );
}

export function ComputerPage() {
  const [info, setInfo] = useState<ComputerInfo | null>(null);
  const [preview, setPreview] = useState<string>("");
  const [question, setQuestion] = useState("What is on my screen? Note any dialogs or errors.");
  const [answer, setAnswer] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [monitor, setMonitor] = useState(0);
  const [ocrText, setOcrText] = useState<string | null>(null);
  const [uiTree, setUiTree] = useState<string | null>(null);
  const [browsers, setBrowsers] = useState<string | null>(null);
  const load = useCallback(() => { void agent.getComputerInfo().then(setInfo).catch((e) => setError(String(e))); }, []);
  useEffect(load, [load]);
  return (
    <div className="page">
      <h2>Computer</h2><p className="subtitle">What Descent can see and control right now. Screenshots are only taken when you ask.</p>
      {info?.emergency_stopped && <div className="card"><b>Emergency stop is active.</b><p className="muted">All automation is blocked.</p><Button appearance="primary" onClick={() => void agent.resetEmergencyStop().then(load)}>Resume automation</Button></div>}
      <div className="grid two">
        <div className="card"><b>Active window</b><p className="muted">{info?.active_window ? `${info.active_window.title} (pid ${info.active_window.process_id})` : "—"}</p>
          <b>Cursor</b><p className="muted">{info ? `${info.cursor[0]}, ${info.cursor[1]}` : "—"}</p>
          <b>Monitors</b>{info?.monitors.map((m) => <p key={m.name} className="muted">{m.name}: {m.width}×{m.height} at {m.x},{m.y}{m.is_primary ? " (primary)" : ""}</p>)}</div>
        <div className="card"><b>Automation controls</b>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 10 }}>
            <Button icon={<Pause24Regular />} onClick={() => void agent.emergencyStop().then(load)}>Emergency stop</Button>
            <Button onClick={load}>Refresh</Button>
            <Button onClick={() => void agent.toggleFloating()}>Floating assistant</Button>
          </div>
          <p className="muted">Emergency stop cancels running tasks, stops speech and blocks all tools until you resume.</p></div>
      </div>
      <div className="card" style={{ marginTop: 14 }}>
        <b>Open windows ({info?.windows.length ?? 0})</b>
        {info?.windows.map((w) => <div key={w.id} className="summary-row"><span>{w.title}</span><span className="muted">pid {w.process_id}{w.is_active ? " · active" : ""}</span></div>)}
      </div>
      <div className="card" style={{ marginTop: 14 }}>
        <b>Screen preview (explicit consent)</b>
        <p className="muted">Captured in memory only, never saved to disk. It is sent to your AI provider only if you ask a question below.</p>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
          <span className="muted">Monitor:</span>
          {(info?.monitors ?? []).map((m, i) => (
            <Button key={m.name + i} appearance={monitor === i ? "primary" : "secondary"} size="small" onClick={() => setMonitor(i)}>{i + 1}. {m.width}×{m.height}</Button>
          ))}
          <Button appearance="primary" onClick={() => void localModels.captureMonitor(monitor).then(setPreview).catch((e) => setError(String(e)))}>Capture this screen now</Button>
          {preview && <Button onClick={() => setPreview("")}>Discard preview</Button>}
          <Button onClick={() => void localModels.ocrScreen(monitor).then((r) => setOcrText(r.map((x) => `[${x.x},${x.y}] ${x.text}`).join("\n") || "No text recognised.")).catch((e) => setError(String(e)))}>Read screen text (on-device OCR)</Button>
          <Button onClick={() => void localModels.inspectUi().then((els) => setUiTree(els.filter((e) => e.name).map((e) => `${"  ".repeat(e.depth)}${e.name} [${e.control_type}] @${e.x},${e.y}${e.patterns.length ? ` (${e.patterns.join(",")})` : ""}`).join("\n") || "No named accessible elements in the active window.")).catch((e) => setError(String(e)))}>Inspect active window (UI Automation)</Button>
          <Button onClick={() => void localModels.browserInfo().then((b) => setBrowsers(b.length ? b.map((x) => `${x.browser}: ${x.tab_title}${x.address_text ? ` — ${x.address_text}` : ""}`).join("\n") : "No browser windows detected.")).catch((e) => setError(String(e)))}>Detect browsers</Button>
        </div>
        {ocrText && <pre className="codeblock">{ocrText}</pre>}
        {uiTree && <pre className="codeblock">{uiTree}</pre>}
        {browsers && <pre className="codeblock">{browsers}</pre>}
        {preview && <img src={preview} alt="Screen preview you captured" style={{ width: "100%", marginTop: 12, borderRadius: 8 }} />}
        <label className="flabel">Ask about your screen</label>
        <Input value={question} onChange={(_, d) => setQuestion(d.value)} style={{ width: "100%" }} />
        <div className="wiz-actions"><span /><Button onClick={() => void agent.askAboutScreen(question).then(setAnswer).catch((e) => setError(String(e)))}>Ask (sends screenshot to your provider)</Button></div>
        {answer && <p style={{ whiteSpace: "pre-wrap" }}>{answer}</p>}
      </div>
      {error && <Text className="error">{error}</Text>}
    </div>
  );
}

export function TasksPage() {
  const [tasks, setTasks] = useState<AgentTaskRecord[]>([]);
  const [execs, setExecs] = useState<ToolExecutionRecord[]>([]);
  const { approvals, resolve } = useApprovals();
  const load = useCallback(() => {
    void agent.listTasks().then(setTasks).catch(() => setTasks([]));
    void agent.listToolExecutions().then(setExecs).catch(() => setExecs([]));
  }, []);
  useEffect(load, [load]);
  useEffect(() => {
    let un: (() => void) | undefined;
    void onAgentEvent(() => load()).then((f) => { un = f; });
    return () => un?.();
  }, [load]);
  return (
    <div className="page">
      <h2>Tasks</h2><p className="subtitle">Agent tasks stored locally, with every tool decision recorded.</p>
      <ApprovalCards approvals={approvals} resolve={(a, ok) => void resolve(a, ok)} />
      <div className="grid">
        {tasks.length === 0 && <div className="card"><Text className="muted">No tasks yet — give Descent an instruction in the Assistant.</Text></div>}
        {tasks.map((t) => (
          <div key={t.id} className="card">
            <div className="summary-row"><span><b>{t.instruction}</b></span><span className={`pill ${t.status === "completed" ? "" : t.status === "failed" ? "warn" : ""}`}>{t.status}</span></div>
            <p className="muted">Started {new Date(t.created_at).toLocaleString()} · step {t.current_step + 1}</p>
            {t.result && <p className="muted">{t.result}</p>}
            {t.error && <Text className="error">{t.error}</Text>}
            {["failed", "cancelled"].includes(t.status) && (
              <div style={{ display: "flex", gap: 8 }}>
                <Button size="small" onClick={() => void agent.runInstruction(t.instruction).then(load)}>Retry as a fresh task (re-plans, never blindly repeats steps)</Button>
              </div>
            )}
            {!["completed", "failed", "cancelled"].includes(t.status) && (
              <div style={{ display: "flex", gap: 8 }}>
                <Button size="small" onClick={() => void agent.pauseTask(t.id).then(load)}>Pause</Button>
                <Button size="small" icon={<Play24Regular />} onClick={() => void agent.resumeTask(t.id).then(load)}>Resume</Button>
                <Button size="small" icon={<Stop24Regular />} onClick={() => void agent.cancelTask(t.id).then(load)}>Cancel</Button>
              </div>
            )}
          </div>
        ))}
      </div>
      <h3>Tool execution history</h3>
      <div className="card grid">
        {execs.length === 0 && <Text className="muted">No tool executions recorded.</Text>}
        {execs.slice(0, 30).map((x) => (
          <div key={x.id} className="summary-row"><span><b>{x.tool}</b> · {x.capability} · {x.decision} · {x.success ? "ok" : "failed"}</span><span className="muted">{new Date(x.created_at).toLocaleTimeString()}</span></div>
        ))}
      </div>
      <p><Button onClick={load}>Refresh</Button></p>
    </div>
  );
}

export function VoicePermissionsSettings({ state }: { state: SetupState }) {
  const [prefs, setPrefs] = useState<VoicePreferences | null>(null);
  const [policy, setPolicy] = useState<{ basic: string; standard: string; advanced: string } | null>(null);
  const [muted, setMuted] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  useEffect(() => {
    void agent.getVoicePrefs().then(setPrefs).catch(() => {});
    void agent.getPolicy().then(setPolicy).catch(() => {});
  }, []);
  async function savePrefs(p: VoicePreferences) {
    setPrefs(p);
    try { await agent.saveVoicePrefs(p); setMsg("Voice settings saved."); } catch (e) { setMsg(String(e)); }
  }
  async function setMode(cat: string, mode: string) {
    try { setPolicy(await agent.setPolicyMode(cat, mode)); setMsg("Permission policy updated."); } catch (e) { setMsg(String(e)); }
  }
  return (
    <div className="grid">
      <div className="card">
        <b>Voice</b>
        <p className="muted">Push-to-talk only — Descent never records in the background. Transcription uses your OpenAI/Groq/custom Whisper-compatible endpoint; speech output uses Windows voices.</p>
        {prefs && <>
          <div className="summary-row"><span>Speak replies aloud</span><Switch checked={prefs.tts_enabled} onChange={(_, d) => void savePrefs({ ...prefs, tts_enabled: d.checked })} /></div>
          <label className="flabel">Speech rate ({prefs.tts_rate.toFixed(2)}×)</label>
          <input type="range" min={0.5} max={2} step={0.05} value={prefs.tts_rate} onChange={(e) => void savePrefs({ ...prefs, tts_rate: Number(e.target.value) })} style={{ width: "100%" }} />
          <div className="summary-row"><span>Microphone muted</span><Switch checked={muted} onChange={(_, d) => { setMuted(d.checked); void agent.setMicMuted(d.checked); }} /></div>
          <p className="muted">Signed in locally as {state.username || "—"}. Wake-word is not implemented (by design — no always-on listening).</p>
        </>}
      </div>
      <div className="card">
        <b>Automation permissions</b>
        <p className="muted">Sending messages, deleting files, installs, purchases and form submissions <b>always</b> ask, whatever you choose here. “Deny” can never be overridden by the AI.</p>
        {policy && (["basic", "standard", "advanced"] as const).map((cat) => (
          <div key={cat} className="summary-row"><span style={{ textTransform: "capitalize" }}>{cat}</span>
            <Select value={policy[cat]} onChange={(_, d) => void setMode(cat, d.value)}>
              <option value="allow">Allow automatically</option>
              <option value="ask">Ask each time</option>
              <option value="deny">Deny</option>
            </Select></div>
        ))}
        <div style={{ display: "flex", gap: 8, marginTop: 10 }}>
          <Button onClick={() => void agent.emergencyStop().then(() => setMsg("Emergency stop active."))}>Emergency stop</Button>
          <Button onClick={() => void agent.resetEmergencyStop().then(() => setMsg("Automation resumed."))}>Resume automation</Button>
        </div>
      </div>
      {msg && <Text className="success">{msg}</Text>}
    </div>
  );
}

export function FloatingAssistant({ state }: { state: SetupState }) {
  const [listening, setListening] = useState(false);
  const [status, setStatus] = useState("Idle");
  const { approvals, resolve } = useApprovals();
  async function mic() {
    if (!listening) {
      try { await agent.voiceStart(); setListening(true); setStatus("Listening…"); } catch (e) { setStatus(String(e)); }
    } else {
      setListening(false);
      try {
        const text = await agent.voiceStopTranscribe();
        setStatus(`Doing: ${text}`);
        await agent.runInstruction(text);
        setStatus("Task started — approve in Descent if asked.");
      } catch (e) { setStatus(String(e)); }
    }
  }
  return (
    <div style={{ padding: 16, background: "#0e1626", height: "100vh" }}>
      <b>Descent{state.username ? ` · ${state.username}` : ""}</b>
      <p className="muted">{listening ? "● Listening…" : status}</p>
      <ApprovalCards approvals={approvals} resolve={(a, ok) => void resolve(a, ok)} />
      <div style={{ display: "flex", gap: 8 }}>
        <Button appearance="primary" icon={<Mic24Regular />} onClick={() => void mic()}>{listening ? "Stop" : "Talk"}</Button>
        <Button icon={<Stop24Regular />} onClick={() => void agent.emergencyStop().then(() => setStatus("Emergency stop active"))}>Stop</Button>
        <Button onClick={() => void agent.showMain()}>Open Descent</Button>
      </div>
    </div>
  );
}
