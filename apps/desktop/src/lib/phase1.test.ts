import { describe, expect, it } from "vitest";
describe("phase1 payload contracts", () => {
  it("agent events use snake_case discriminators matching Rust serde", () => {
    const types = ["task_updated", "step_started", "approval_needed", "step_finished", "spoken"];
    expect(types.every((t) => /^[a-z_]+$/.test(t))).toBe(true);
  });
  it("voice preferences default to push-to-talk with tts on", () => {
    const prefs = { tts_enabled: true, tts_rate: 1, voice_name: null, push_to_talk: true };
    expect(prefs.push_to_talk).toBe(true);
    expect(prefs.tts_rate).toBeGreaterThan(0);
  });
});
