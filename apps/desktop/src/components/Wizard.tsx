import { useState } from "react";
import { Button, Field, Input, Radio, RadioGroup, Spinner, Text } from "@fluentui/react-components";
import { Eye16Regular, EyeOff16Regular, Key16Regular } from "@fluentui/react-icons";
import { api, type ProviderId, type SetupState } from "../lib/api";
import { PROVIDERS } from "../lib/providers";
import logoUrl from "../assets/logo.png";
import { validateApiKey, validateEndpoint, validateUsername } from "../lib/validation";

type Step = 0 | 1 | 2 | 3 | 4;

export default function Wizard({ initial, onDone }: { initial: SetupState; onDone: (s: SetupState) => void }) {
  const [step, setStep] = useState<Step>(0);
  const [username, setUsername] = useState(initial.username);
  const [provider, setProvider] = useState<ProviderId>(initial.provider ?? "openai");
  const [model, setModel] = useState(initial.model || PROVIDERS[0].defaultModel);
  const [endpoint, setEndpoint] = useState(initial.endpoint ?? "");
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [skipAi, setSkipAi] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [tested, setTested] = useState<string | null>(null);
  const [finalState, setFinalState] = useState<SetupState | null>(null);

  const info = PROVIDERS.find((p) => p.id === provider)!;
  const isLocal = info.local;

  function pickProvider(id: ProviderId) {
    setProvider(id); setTested(null); setError(null);
    const p = PROVIDERS.find((x) => x.id === id)!;
    setModel(p.defaultModel);
    setEndpoint(p.defaultEndpoint ?? "");
  }

  async function testAndSave(): Promise<boolean> {
    setError(null);
    if (isLocal) {
      setBusy(true);
      try {
        const s = await api.saveProvider({
          provider, model: model.trim(),
          endpoint: endpoint.trim() ? endpoint.trim() : null, api_key: null,
        });
        setTested(`Connected to ${info.name} locally.`); setFinalState(s); return true;
      } catch (e) { setError(`Could not reach ${info.name} at ${endpoint || info.defaultEndpoint}. Is the runtime running? ${String(e)}`); return false; }
      finally { setBusy(false); }
    }
    if (provider === "custom") {
      const e = validateEndpoint(endpoint); if (e) { setError(e); return false; }
      if (!model.trim()) { setError("Enter the model identifier exposed by your endpoint."); return false; }
    }
    const k = validateApiKey(apiKey); if (k) { setError(k); return false; }
    setBusy(true);
    try {
      // save_provider_config re-tests the connection in Rust and only then
      // stores the key in the OS credential manager.
      const s = await api.saveProvider({
        provider, model: model.trim(),
        endpoint: provider === "custom" ? endpoint.trim() : null, api_key: apiKey,
      });
      setTested(`Connected to ${info.name}.`); setFinalState(s); return true;
    } catch (e) { setError(`Connection failed: ${String(e)}`); return false; }
    finally { setBusy(false); }
  }

  async function finish(skipped: boolean, alreadySaved = false) {
    setBusy(true); setError(null);
    try {
      await api.saveUsername(username);
      if (!skipped && !alreadySaved) { const ok = await testAndSave(); if (!ok) return; }
      const s = await api.completeSetup(skipped);
      setFinalState(s); setStep(4);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <div className="wizard-wrap">
      <div className="wizard">
        <div className="steps">{[0, 1, 2, 3, 4].map((i) => <span key={i} className={i <= step ? "on" : ""} />)}</div>

        {step === 0 && (
          <>
            <img className="wizard-logo" src={logoUrl} alt="Descent logo" />
            <h2>Welcome to Descent</h2>
            <p className="lead">Your AI desktop assistant. Configured and controlled by you.</p>
            <p className="lead">
              Descent uses <b>your own AI API credentials</b> and talks directly to the provider you choose —
              there is no Descent account, backend, or subscription. Your name and settings stay on this PC,
              and your API key is stored in Windows Credential Manager, never in plain text.
            </p>
            <div className="wiz-actions"><span /><Button appearance="primary" size="large" onClick={() => setStep(1)}>Get Started</Button></div>
          </>
        )}

        {step === 1 && (
          <>
            <h2>What should Descent call you?</h2>
            <p className="lead">This stays on this device. Descent will use it naturally in conversations, and you can change it later in Settings.</p>
            <Field label="Your name" validationMessage={username ? validateUsername(username) ?? undefined : undefined}>
              <Input size="large" placeholder="e.g. Naaz, Alex, Developer404" value={username}
                onChange={(_, d) => setUsername(d.value)} onKeyDown={(e) => e.key === "Enter" && !validateUsername(username) && setStep(2)} />
            </Field>
            {error && <Text className="error">{error}</Text>}
            <div className="wiz-actions">
              <Button onClick={() => setStep(0)}>Back</Button>
              <Button appearance="primary" size="large" disabled={!!validateUsername(username)}
                onClick={async () => { setBusy(true); try { await api.saveUsername(username.trim()); setStep(2); } catch (e) { setError(String(e)); } finally { setBusy(false); } }}>
                {busy ? <Spinner size="tiny" /> : "Continue"}
              </Button>
            </div>
          </>
        )}

        {step === 2 && (
          <>
            <h2>Choose your AI provider</h2>
            <p className="lead">You can switch providers or models later in Settings.</p>
            <RadioGroup value={provider} onChange={(_, d) => pickProvider(d.value as ProviderId)}>
              <div className="grid">
                {PROVIDERS.map((p) => (
                  <div key={p.id} className={`card provider ${provider === p.id ? "sel" : ""}`}>
                    <Radio value={p.id} label="" />
                    <div><b>{p.name}</b><div className="muted">{p.description}</div></div>
                  </div>
                ))}
              </div>
            </RadioGroup>
            {(provider === "custom" || isLocal) && (
              <>
                <label className="flabel">API endpoint</label>
                <Input placeholder={info.defaultEndpoint ?? "https://example.com/v1"} value={endpoint} onChange={(_, d) => setEndpoint(d.value)} style={{ width: "100%" }} />
                <label className="flabel">Model identifier</label>
                <Input placeholder={isLocal ? "e.g. Qwen2.5:7b" : "e.g. llama3.1"} value={model} onChange={(_, d) => setModel(d.value)} style={{ width: "100%" }} />
                {isLocal && <p className="muted">Make sure {info.name.split(" ")[0]} is running first. You can discover and switch models later on the Models page — Descent never downloads models for you.</p>}
              </>
            )}
            <div className="wiz-actions">
              <Button onClick={() => setStep(1)}>Back</Button>
              <Button appearance="primary" size="large" onClick={() => setStep(3)}>Continue</Button>
            </div>
          </>
        )}

        {step === 3 && (
          <>
            <h2>Enter your API key</h2>
            <p className="lead">
              Your key for <b>{info.name}</b> is sent directly to that provider to verify it, then stored in
              Windows Credential Manager. Descent never sees or stores it anywhere else.
            </p>
            {provider !== "custom" && info.models.length > 0 && (
              <>
                <label className="flabel">Model</label>
                <Input value={model} onChange={(_, d) => setModel(d.value)} style={{ width: "100%" }} placeholder={info.defaultModel} />
              </>
            )}
            {isLocal ? (
              <p className="lead">No API key is needed — {info.name} runs on this PC and nothing is sent to the cloud. Click <b>Test &amp; Continue</b> and Descent will check the runtime at <code>{endpoint || info.defaultEndpoint}</code> with model <code>{model}</code>.</p>
            ) : (<>
            <label className="flabel">API key</label>
            <Input type={showKey ? "text" : "password"} placeholder="Paste your API key" value={apiKey}
              onChange={(_, d) => { setApiKey(d.value); setTested(null); }} style={{ width: "100%" }}
              contentBefore={<Key16Regular />}
              contentAfter={
                <Button appearance="transparent" size="small" icon={showKey ? <EyeOff16Regular /> : <Eye16Regular />}
                  onClick={() => setShowKey(!showKey)}>{showKey ? "Hide" : "Show"}</Button>
              } />
            </>)}
            {tested && <Text className="success">✓ {tested}</Text>}
            {error && <Text className="error">{error}</Text>}
            {skipAi && <Text className="error">AI features will remain unavailable until you configure a provider in Settings.</Text>}
            <div className="wiz-actions">
              <Button onClick={() => setStep(2)}>Back</Button>
              <span style={{ display: "flex", gap: 8 }}>
                <Button disabled={busy} onClick={() => { setSkipAi(true); void finish(true); }}>Skip AI setup</Button>
                <Button appearance="primary" size="large" disabled={busy || (!isLocal && !apiKey)}
                  onClick={async () => { const ok = await testAndSave(); if (ok) await finish(false, true); }}>
                  {busy ? <Spinner size="tiny" /> : "Test & Continue"}
                </Button>
              </span>
            </div>
          </>
        )}

        {step === 4 && (
          <>
            <h2>You're ready to use Descent.</h2>
            <p className="lead">Here's what you configured:</p>
            <div className="summary-row"><span className="muted">Name</span><b>{finalState?.username || username.trim()}</b></div>
            <div className="summary-row"><span className="muted">AI provider</span><b>{skipAi ? "Not configured" : info.name}</b></div>
            <div className="summary-row"><span className="muted">Configuration</span>
              {skipAi ? <span className="pill warn">AI not configured — set it up in Models/Settings</span> : <span className="pill">{isLocal ? "Connected locally — no key needed" : "Connected & key stored securely"}</span>}
            </div>
            <div className="wiz-actions"><span />
              <Button appearance="primary" size="large" onClick={() => finalState && onDone(finalState)}>Launch Descent</Button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
